//! Two permanent deck strips share one transport and one effect editor.
//!
//! PRESETS focuses transport and routes FX. SELECT crossfades in MIX,
//! browses in the library, and picks the FX or EQ row. GLO gives K1 to the
//! final limiter without changing any deck or controller target.

#[cfg(feature = "browser")]
pub(crate) mod key_sync;
#[cfg(feature = "browser")]
mod octaves;
#[cfg(feature = "browser")]
mod pads;
mod routing;
mod steps;
pub(crate) use routing::{Layer, PanelRouter};
mod tempo;

#[cfg(all(not(target_os = "none"), any(feature = "browser", test)))]
use fm1_controls::Switch;
use fm1_controls::{
    Button, Encoder, Leds, PianoKey, PlayColor, Scan,
    buttons::{ButtonGroup, ButtonLights, FunctionButtonId as Id, FunctionButtons, Rate},
    turn_bounded,
};
use wavegraph_fm1_core::lamps::{DimPwm, PULSE_FLOOR};

/// Independent inserts on each strip. The controller addresses one at a time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Filter,
    Reverb,
}

/// Each FILTER knob follows its own insert or one of its deck's two
/// Beat FX controls. The selected insert already lives on the deck.
#[cfg(feature = "browser")]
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

/// The two strips have independent units. Master processes the mix instead.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    A,
    B,
    Master,
}

impl Route {
    pub(crate) const DECKS: [Self; 2] = [Self::A, Self::B];

    pub(crate) const fn index(self) -> u8 {
        match self {
            Self::A => 0,
            Self::B => 1,
            Self::Master => 2,
        }
    }

    fn turn(self, ticks: i8) -> Self {
        match turn_bounded(self.index(), ticks, 1, 0..=2) {
            0 => Self::A,
            1 => Self::B,
            _ => Self::Master,
        }
    }
}

/// One unit keeps its settings even when bypassed or another is edited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BeatFx {
    pub route: Route,
    pub beat: Beat,
    /// Wet depth in percent, retained across bypass.
    pub depth: u8,
    pub enabled: bool,
    /// Each step doubles the period, starting at 1/8 beat.
    pub division: u8,
    // A, B, and Master each own a full bar, even in a two-step loop.
    pub(crate) pattern: wavegraph_fx::StepPattern,
}

impl BeatFx {
    pub const fn new() -> Self {
        Self {
            route: Route::A,
            beat: Beat::Echo,
            depth: 35,
            enabled: false,
            division: 3,
            // Alternate passes and rests, starting on the downbeat.
            pattern: wavegraph_fx::StepPattern::from_bits(0x5555),
        }
    }

    /// Echo and Spiral select a delay tap. Flanger sweeps its short
    /// delay over up to four bars, and Slicer gates up to one bar.
    pub(crate) fn max_division(self) -> u8 {
        match self.beat {
            Beat::Echo | Beat::Spiral | Beat::Slicer => 5,
            Beat::Flanger => 7,
        }
    }

    fn algorithm(&mut self, ticks: i8) {
        let current = match self.beat {
            Beat::Echo => 0_i16,
            Beat::Spiral => 1,
            Beat::Flanger => 2,
            Beat::Slicer => 3,
        };
        self.set_beat(
            match current.saturating_add(i16::from(ticks)).rem_euclid(4) {
                0 => Beat::Echo,
                1 => Beat::Spiral,
                2 => Beat::Flanger,
                _ => Beat::Slicer,
            },
        );
    }

    fn set_beat(&mut self, beat: Beat) {
        self.beat = beat;
        self.division = self.division.min(self.max_division());
    }
}

/// Editor selection stays on the panel. Sending all three sets of
/// parameters to the audio worker keeps browsing independent of the mix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BeatRack {
    units: [BeatFx; 3],
}

impl BeatRack {
    pub const fn new() -> Self {
        let a = BeatFx::new();
        Self {
            units: [
                a,
                BeatFx {
                    route: Route::B,
                    ..a
                },
                BeatFx {
                    route: Route::Master,
                    ..a
                },
            ],
        }
    }

    pub fn unit(&self, route: Route) -> BeatFx {
        self.units[usize::from(route.index())]
    }

    pub fn unit_mut(&mut self, route: Route) -> &mut BeatFx {
        &mut self.units[usize::from(route.index())]
    }

    pub fn master(&self) -> bool {
        self.unit(Route::Master).enabled
    }

    fn any_enabled(&self) -> bool {
        self.units.iter().any(|unit| unit.enabled)
    }

    /// Master reuses a deck processor. Bypassing a unit must never
    /// unmute an effect that was playing in the other mode.
    pub(crate) fn enable(&mut self, route: Route, enabled: bool) {
        if enabled {
            if route == Route::Master {
                for deck in Route::DECKS {
                    self.unit_mut(deck).enabled = false;
                }
            } else {
                self.unit_mut(Route::Master).enabled = false;
            }
        }
        self.unit_mut(route).enabled = enabled;
    }
}

/// Each bank changes what the same four physical encoders do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bank {
    Mix,
    Fx,
    Master,
}

/// One detent per dB, starting at unity. Zero bypasses the limiter.
pub(crate) const MAX_DRIVE_DB: u8 = 12;

/// The reason a SYNC press could not link the decks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SyncUnavailable {
    Tracks,
    Analysis,
    Range,
}

/// The half-open interval is fixed in source frames when the pad lands.
/// Pitch, SYNC, and later tempo estimates must not move either endpoint.
#[cfg(feature = "browser")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BeatLoop {
    pub start: u32,
    pub end: core::num::NonZeroU32,
    pad: u8,
}

/// One deck's transport, platter, and insert.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    pub playing: bool,
    /// Strip gains in whole dB, low to high, before the insert.
    pub eq: [i8; 3],
    /// Value of the other insert. Switching the knob between filter
    /// and room must leave both processors at their current settings.
    pub other_amount: i8,
    /// Browser firmware always uses USB. Host previews can also use the demo.
    #[cfg(feature = "browser")]
    pub usb: bool,
    #[cfg(feature = "browser")]
    pub usb_audio: crate::stream::State,
    #[cfg(feature = "browser")]
    pub(crate) beat_loop: Option<BeatLoop>,
    /// Raw hundredths of BPM travel with this deck in the CPU1 job.
    /// Zero means the track has no reliable tempo yet.
    #[cfg(feature = "browser")]
    recording_bpm: u32,
    /// A change requests a jump, even if already paused.
    pub cue: u8,
    /// Absolute PCM frame on USB, or cyclic Q32 beats on a demo record.
    #[cfg(feature = "browser")]
    pub seek: u64,
    /// Touch stops the motor while leaving the platter free to move.
    #[cfg(feature = "browser")]
    pub hold: bool,
    /// Wrapping displacement since the last cue, in quarter ticks.
    #[cfg(feature = "browser")]
    pub jog: i32,
    /// Sender clock of the latest displacement, modulo 8192 milliseconds.
    #[cfg(feature = "browser")]
    pub jog_ms: Option<u16>,
    /// Momentary rim bend in tenths of a percent.
    #[cfg(feature = "browser")]
    pub bend: i8,
    /// Crossfader multiplier in Q7, where 128 is unity.
    #[cfg(feature = "browser")]
    pub cross: u8,
    /// Tenths of a percent relative to the recording, from -80 to 80.
    pub pitch: i16,
    /// Only the paired tempo transition can change this snapshot.
    sync: Option<tempo::Match>,
    /// Hold the musical pitch independently of the transport speed.
    #[cfg(feature = "browser")]
    pub key_lock: bool,
    /// Signed transposition relative to the recording. Bypass retains it.
    #[cfg(feature = "browser")]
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
    /// Limit in tenths of a percent, before momentary pitch bend.
    pub(crate) const PITCH_LIMIT: i16 = 80;

    pub(crate) fn insert_amount(&self, channel: Channel) -> i8 {
        if self.channel == channel {
            self.amount
        } else {
            self.other_amount
        }
    }

    #[cfg(feature = "browser")]
    pub(crate) fn select_insert(&mut self, channel: Channel) {
        if self.channel != channel {
            core::mem::swap(&mut self.amount, &mut self.other_amount);
            self.channel = channel;
        }
    }

    /// Persistent tempo in parts per thousand. One pitch detent is 0.1%.
    /// Show the setting even with the motor stopped or a hand on the rim.
    pub(crate) fn tempo_rate(&self) -> i16 {
        1000_i16.saturating_add(self.pitch.clamp(-Self::PITCH_LIMIT, Self::PITCH_LIMIT))
    }

    /// Both the USB resampler and the beat clock use this running rate.
    /// Combine the two momentary nudges before enforcing the 4% limit.
    pub(crate) fn motor_rate(&self) -> i16 {
        let bend = 40_i16.saturating_mul(i16::from(self.nudge));
        #[cfg(feature = "browser")]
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

    /// Scrubbing and nudging need audio at the current position.
    fn platter_ready(&self) -> bool {
        #[cfg(feature = "browser")]
        if self.usb {
            return self.usb_audio == crate::stream::State::Ready;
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
            eq: [0; 3],
            other_amount: 0,
            #[cfg(feature = "browser")]
            usb: cfg!(target_os = "none"),
            #[cfg(feature = "browser")]
            usb_audio: crate::stream::State::Empty,
            #[cfg(feature = "browser")]
            beat_loop: None,
            #[cfg(feature = "browser")]
            recording_bpm: 0,
            cue: 0,
            #[cfg(feature = "browser")]
            seek: 0,
            #[cfg(feature = "browser")]
            hold: false,
            #[cfg(feature = "browser")]
            jog: 0,
            #[cfg(feature = "browser")]
            jog_ms: None,
            #[cfg(feature = "browser")]
            bend: 0,
            #[cfg(feature = "browser")]
            cross: 128,
            pitch: 0,
            sync: None,
            #[cfg(feature = "browser")]
            key_lock: false,
            #[cfg(feature = "browser")]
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
        #[cfg(feature = "browser")]
        {
            self.key_lock = usb;
            self.semitones = 0;
        }
    }

    #[cfg(feature = "browser")]
    pub(crate) fn loop_pad(&self) -> Option<u8> {
        self.beat_loop.map(|span| span.pad)
    }

    #[cfg(feature = "browser")]
    pub(crate) fn toggle_loop(&mut self, pad: u8, at: u64, rate48: bool) {
        if self.loop_pad() == Some(pad) {
            self.beat_loop = None;
            return;
        }
        if !self.usb
            || !self.playing
            || self.usb_audio != crate::stream::State::Ready
            || self.hold
            || self.scrub != 0
            || pad >= 8
        {
            return;
        }
        let Ok(start) = u32::try_from(at) else { return };
        // At B hundredths of a BPM, an eighth beat lasts 60 * 100 / (8 * B)
        // seconds. Double it per pad and round just once, at the source rate.
        let bpm = match self.fx_tempo().0 {
            b @ 300..=99_999 => u64::from(b),
            _ => 12_800,
        };
        let rate = if rate48 { 48_000_u64 } else { 44_100 };
        let scaled = rate.saturating_mul(750) << pad;
        let frames = scaled
            .saturating_add(bpm >> 1)
            .checked_div(bpm)
            .expect("positive tempo");
        let Ok(length) = u32::try_from(frames) else {
            return;
        };
        if let Some(end) = start
            .checked_add(length)
            .and_then(core::num::NonZeroU32::new)
        {
            self.beat_loop = Some(BeatLoop { start, end, pad });
        }
    }

    pub(crate) fn jump(&mut self, position: u64) {
        self.cue = self.cue.wrapping_add(1);
        #[cfg(feature = "browser")]
        if self.usb_audio == crate::stream::State::Ready {
            self.usb_audio = crate::stream::State::Seeking;
        }
        #[cfg(feature = "browser")]
        {
            self.seek = position & ((1 << 39) - 1);
            self.beat_loop = None;
            self.jog = 0;
            self.jog_ms = None;
        }
        #[cfg(not(feature = "browser"))]
        debug_assert_eq!(position, 0);
    }

    fn mix(&mut self, outer: i8, inner: i8) {
        self.pitch = self
            .pitch
            .saturating_add(i16::from(outer))
            .clamp(-Self::PITCH_LIMIT, Self::PITCH_LIMIT);
        self.gain = turn_bounded(self.gain, inner, 2, 0..=100);
    }

    pub(crate) fn inserts(&mut self, filter: i8, reverb: i8) {
        self.adjust_inserts(filter.saturating_mul(2), reverb.saturating_mul(2));
    }

    /// Apply changes in parameter units. Panel detents move two units
    /// and the shared MIDI knob can also move a single unit.
    pub(crate) fn adjust_inserts(&mut self, filter: i8, reverb: i8) {
        let (cutoff, room) = match self.channel {
            Channel::Filter => (&mut self.amount, &mut self.other_amount),
            Channel::Reverb => (&mut self.other_amount, &mut self.amount),
        };
        // Land on dry when a two-unit step would cross zero.
        if (*cutoff == 1 && filter == -2) || (*cutoff == -1 && filter == 2) {
            *cutoff = 0;
        } else {
            *cutoff = cutoff.saturating_add(filter).clamp(-50, 50);
        }
        *room = room.saturating_add(reverb).clamp(0, 100);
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

/// Keep both PWM clocks with the scanner, outside the mixer snapshots.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PanelLights {
    buttons: ButtonLights,
    dim: DimPwm,
    half: bool,
    pub(crate) steps: [Option<u8>; 3],
}

impl Default for PanelLights {
    fn default() -> Self {
        Self {
            buttons: ButtonLights::with_floor(PULSE_FLOOR).expect("valid pulse floor"),
            dim: DimPwm::default(),
            half: false,
            steps: [None; 3],
        }
    }
}

/// State updated once per completed, debounced panel sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    #[cfg(feature = "led-lab")]
    pub(crate) lab: crate::led_lab::Lab,
    #[cfg(feature = "browser")]
    pub(crate) intro: crate::startup::Intro,
    #[cfg(feature = "browser")]
    pub(crate) startup: crate::startup::Startup,
    #[cfg(feature = "browser")]
    pub(crate) browser: crate::browser::Input,
    pub decks: [Settings; 2],
    #[cfg(feature = "browser")]
    supplied: [bool; 2],
    #[cfg(feature = "browser")]
    pub(crate) keys: [Option<wavegraph_media::key::Key>; 2],
    /// A gesture can begin and end between LCD frames. Only assigning
    /// another track can rearm the indicator after the first gesture.
    #[cfg(feature = "browser")]
    pub(crate) load_indicator: [bool; 2],
    #[cfg(feature = "browser")]
    key_synced: [bool; 2],
    #[cfg(feature = "browser")]
    octave: Option<octaves::Press>,
    /// Sequence number and result of the latest SYNC request. Repeated
    /// presses can refresh the same notice without a clock in the controls.
    #[cfg(feature = "browser")]
    pub(crate) sync_notice: (u8, Option<SyncUnavailable>),
    /// Only CPU0 needs the markers. Keep them out of each audio job.
    #[cfg(feature = "browser")]
    pub(crate) cues: [wavegraph_dj_core::Cues; 2],
    #[cfg(all(feature = "browser", any(target_os = "none", test)))]
    pub(crate) cue_save: crate::hot_cues::Save,
    #[cfg(all(feature = "browser", any(target_os = "none", test)))]
    pub(crate) volatile_cues: bool,
    pub focus: usize,
    #[cfg(feature = "browser")]
    transport: wavegraph_dj_core::DeckFocus,
    pub overview: bool,
    pub bank: Bank,
    pub(crate) eq_row: bool,
    drive_db: u8,
    bypassed: bool,
    pub fx: BeatRack,
    pub(crate) editor: Route,
    #[cfg(feature = "browser")]
    modes: pads::FxModes,
    pub diagnostics: bool,
    /// Confirmed by the panel scanner, independent of audio dropouts.
    pub battery_low: bool,
    /// A latched FFT failure removes key editing until the next boot.
    #[cfg(feature = "browser")]
    pub key_fault: bool,
    #[cfg(feature = "browser")]
    pub crossfader: u8,
    #[cfg(feature = "browser")]
    pub retry: u8,
    /// A paused pairing attempt can claim ARP outside the library.
    #[cfg(feature = "browser")]
    pub pairing_failed: bool,
}

impl Controls {
    pub const fn new() -> Self {
        let decks = [Settings::new(); 2];
        Self {
            #[cfg(feature = "led-lab")]
            lab: crate::led_lab::Lab::new(),
            #[cfg(feature = "browser")]
            intro: crate::startup::Intro::Skip,
            #[cfg(feature = "browser")]
            startup: crate::startup::Startup::Running,
            #[cfg(feature = "browser")]
            browser: crate::browser::Input::new(),
            decks,
            #[cfg(feature = "browser")]
            supplied: [false; 2],
            #[cfg(feature = "browser")]
            keys: [None; 2],
            #[cfg(feature = "browser")]
            load_indicator: [false; 2],
            #[cfg(feature = "browser")]
            key_synced: [false; 2],
            #[cfg(feature = "browser")]
            octave: None,
            #[cfg(feature = "browser")]
            sync_notice: (0, None),
            #[cfg(feature = "browser")]
            cues: [wavegraph_dj_core::Cues::EMPTY; 2],
            #[cfg(all(feature = "browser", any(target_os = "none", test)))]
            cue_save: crate::hot_cues::Save::Clean,
            #[cfg(all(feature = "browser", any(target_os = "none", test)))]
            volatile_cues: false,
            focus: 0,
            #[cfg(feature = "browser")]
            transport: wavegraph_dj_core::DeckFocus::new(),
            overview: true,
            bank: Bank::Mix,
            eq_row: false,
            drive_db: 0,
            bypassed: false,
            fx: BeatRack::new(),
            editor: Route::A,
            #[cfg(feature = "browser")]
            modes: pads::FxModes::new(),
            diagnostics: false,
            battery_low: false,
            #[cfg(feature = "browser")]
            key_fault: false,
            #[cfg(feature = "browser")]
            crossfader: 64,
            #[cfg(feature = "browser")]
            retry: 0,
            #[cfg(feature = "browser")]
            pairing_failed: false,
        }
    }

    pub(crate) fn programmed_drive(&self) -> u8 {
        self.drive_db
    }

    /// Only the audible drive crosses to CPU1. SEL can recall the setting
    /// after a dry comparison, even if the performer closed the panel.
    pub(crate) fn master_drive(&self) -> u8 {
        if self.bypassed { 0 } else { self.drive_db }
    }

    pub(crate) fn edited_fx(&self) -> BeatFx {
        self.fx.unit(self.editor)
    }

    /// The extra EQ row borrows the overview space. Keep the player's
    /// preference intact across panel, controller, and HOME transitions.
    pub(crate) fn show_overview(&self) -> bool {
        self.overview && self.bank != Bank::Fx
    }

    /// Master has no strip of its own. Keep the focused strip's two
    /// inserts accessible while editing the effect on the master bus.
    pub(crate) fn insert_deck(&self) -> usize {
        match self.editor {
            Route::A => 0,
            Route::B => 1,
            Route::Master => self.focus,
        }
    }

    #[cfg(all(feature = "browser", any(target_os = "none", test)))]
    pub(crate) fn stopped(&self) -> bool {
        use crate::stream::State;
        self.intro == crate::startup::Intro::Skip
            && !self.startup.waiting()
            && !self.browser.open
            && self.decks.iter().all(|d| {
                !d.playing
                    && !d.hold
                    && d.scrub == 0
                    && d.nudge == 0
                    && d.bend == 0
                    && !matches!(d.usb_audio, State::Loading | State::Seeking)
            })
            && !self.cues.iter().any(wavegraph_dj_core::Cues::previewing)
    }

    #[cfg(all(feature = "browser", any(target_os = "none", test)))]
    fn can_save(&self) -> bool {
        use crate::hot_cues::Save;
        #[cfg(feature = "led-lab")]
        if self.lab.open {
            return false;
        }
        matches!(self.cue_save, Save::Dirty(_) | Save::Failed) && self.stopped()
    }

    #[cfg(all(feature = "browser", any(target_os = "none", test)))]
    pub(crate) fn watch_cues(&mut self) -> bool {
        use crate::hot_cues::Save;
        if !matches!(self.cue_save, Save::Dirty(_)) {
            return false;
        }
        if !self.can_save() {
            self.cue_save = Save::Dirty(0);
            return false;
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn buttons(&self) -> FunctionButtons {
        self.panel(self.focus).0
    }

    /// USB and MIDI can change the page between sweeps. Bind the function
    /// buttons and both platters from live state for input, then again after
    /// dispatch for the lights. Modal pages leave both platters unbound.
    fn panel(&self, focus: usize) -> (FunctionButtons, bool) {
        let mut buttons = FunctionButtons::new();
        #[cfg(all(feature = "browser", any(target_os = "none", test)))]
        if self.cue_save.busy() {
            buttons.register(Id::Save).steady();
            return (buttons, false);
        } else if self.can_save() {
            let lamp = buttons.register(Id::Save);
            if self.cue_save == crate::hot_cues::Save::Failed {
                lamp.blink(Rate::Slow);
            } else {
                lamp.pulse(Rate::Slow);
            }
        }
        buttons.register(Id::Home);
        #[cfg(feature = "led-lab")]
        if self.lab.register(&mut buttons) {
            return (buttons, false);
        }
        #[cfg(feature = "browser")]
        if self.pairing_failed && !self.browser.open {
            buttons.register(Id::Arp);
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
            return (buttons, false);
        }

        if self.bank != Bank::Fx {
            buttons.register_toggle(Id::Env).steady();
            buttons.set_on(Id::Env, self.overview);
        }
        #[cfg(feature = "browser")]
        let browsing = self.browser.open;
        #[cfg(not(feature = "browser"))]
        let browsing = false;
        // FX reports the whole rack even when the panel is hidden.
        // In the editor, SEL reports just the selected unit.
        let fx = buttons.register(Id::Fx);
        if self.fx.any_enabled() {
            fx.blink(Rate::Slow);
        }
        let glo = buttons.register(Id::Glo);
        if !browsing && self.bank == Bank::Master {
            glo.blink(Rate::Slow);
        }
        match self.bank {
            #[cfg(feature = "browser")]
            _ if browsing => {
                buttons.register(Id::Arp);
                buttons.register(Id::Sel);
            }
            Bank::Master => {
                // SEL toggles bypass. Its engaged state is dim. At zero
                // drive there is no audible comparison to offer.
                if self.drive_db != 0 {
                    buttons.register_toggle(Id::Sel).dim();
                    buttons.set_on(Id::Sel, self.bypassed);
                }
            }
            #[cfg(feature = "browser")]
            Bank::Mix => {
                let lamp = buttons.register(Id::Sel);
                // Match the invitation until either deck has a track.
                if self
                    .decks
                    .iter()
                    .all(|d| d.usb && d.usb_audio == crate::stream::State::Empty)
                {
                    lamp.pulse(Rate::Slow);
                }
            }
            // The demo also offers Beat FX bypass in MIX.
            _ => {
                let lamp = buttons.register(Id::Sel);
                if !self.edited_fx().enabled {
                    lamp.dim();
                }
            }
        }
        self.focused_buttons(&mut buttons, focus);
        (buttons, true)
    }

    /// Bind the destination deck before sampling a simultaneous PRESETS
    /// turn and button press. In the library ARP belongs to the browser.
    fn focused_buttons(&self, buttons: &mut FunctionButtons, focus: usize) {
        let deck = &self.decks[focus];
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
        #[cfg(feature = "browser")]
        if self.bank == Bank::Mix {
            if !self.can_edit_key(focus) {
                buttons.unregister(Id::Edit);
            } else if deck.key_lock {
                buttons.register(Id::Edit).steady();
            } else {
                buttons.register(Id::Edit).dim();
            }
            if self.key_match(focus).is_some() {
                buttons.register_toggle(Id::Lfo).blink(Rate::Slow);
                buttons.set_on(Id::Lfo, self.key_synced[focus]);
            }
        }
    }

    pub fn scan(&mut self, router: &mut PanelRouter, scan: &Scan) {
        self.battery_low = scan.battery_low() == Some(true);
        self.route(router, scan, |encoder| scan.encoder_delta(encoder));
    }

    /// Recovery owns the chord on every page. Keep signaling a hold until
    /// release so a full service queue can retry without also resetting key.
    #[cfg(any(target_os = "none", test))]
    pub(crate) fn scan_panel(
        &mut self,
        router: &mut PanelRouter,
        scan: &Scan,
        recovery: &mut fm1_controls::TapHold,
        now: u32,
    ) -> bool {
        let both = scan.is_down(Button::OctaveDown) && scan.is_down(Button::OctaveUp);
        let reset = recovery.update_level(both, now);
        self.scan(router, scan);
        #[cfg(feature = "browser")]
        if reset {
            self.octave = None;
        }
        reset
    }

    #[cfg(feature = "browser")]
    pub(crate) fn running(&self) -> [bool; 2] {
        [0, 1].map(|i| self.decks[i].playing && !self.cues[i].previewing())
    }

    #[cfg(feature = "browser")]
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
        if self.octave.is_some_and(|press| press.deck.index() == index) {
            self.octave = None;
        }
        self.decks[index].set_usb(true);
        self.load_indicator[index] = true;
        #[cfg(feature = "browser")]
        {
            self.keys[index] = None;
            self.key_synced[index] = false;
            if self.key_fault {
                self.decks[index].key_lock = false;
            }
        }
        self.cues[index] = wavegraph_dj_core::Cues::EMPTY;
        true
    }

    #[cfg(feature = "browser")]
    pub(crate) fn clear_usb(&mut self) {
        self.unlink();
        self.octave = None;
        self.load_indicator = [false; 2];
        self.supplied = [false; 2];
        #[cfg(feature = "browser")]
        {
            self.keys = [None; 2];
            self.key_synced = [false; 2];
        }
        self.startup.mount(false);
        self.cues.fill(wavegraph_dj_core::Cues::EMPTY);
        self.transport = wavegraph_dj_core::DeckFocus::new();
        for deck in &mut self.decks {
            deck.recording_bpm = 0;
            // An empty port can retry during the boot scratch. Avoid
            // issuing a new cue unless a real assignment was lost.
            if deck.usb && deck.usb_audio != crate::stream::State::Empty {
                deck.set_usb(false);
            }
        }
    }

    /// The host preview supplies detents separately. Build a debounced
    /// sweep so its button presses use the same registrations as hardware.
    #[cfg(all(not(target_os = "none"), any(feature = "browser", test)))]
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
        // This helper synthesizes isolated presses. Tests that hold a
        // switch across sweeps use scan with a persistent PanelRouter.
        self.route(
            &mut PanelRouter::new(),
            &Scan::from_switches(&before, &now),
            turn,
        );
    }

    /// A modal sweep consumes all performance inputs, including releases.
    /// Retire held keys even on the sweep that dismisses the modal.
    #[cfg(feature = "browser")]
    fn suspend(&mut self, router: &mut PanelRouter, scan: &Scan) {
        router.route(&fm1_controls::layers::Layout::new(Layer::Modal), scan);
        for deck in &mut self.decks {
            deck.nudge = 0;
            deck.scrub = 0;
        }
    }

    pub(crate) fn route(
        &mut self,
        router: &mut PanelRouter,
        scan: &Scan,
        turn: impl Fn(Encoder) -> i8,
    ) {
        // A toggle must start with the destination deck's state before
        // update consumes the edge. Only commit focus after modal pages.
        let presets = turn(Encoder::Presets);
        let route = if self.bank == Bank::Fx || self.editor == Route::Master {
            self.editor
        } else {
            Route::DECKS[self.focus]
        }
        .turn(presets);
        let focus = match presets {
            0 => self.focus,
            _ if self.fx_visible() => match route {
                Route::A => 0,
                Route::B => 1,
                Route::Master => self.focus,
            },
            direction => usize::from(direction > 0),
        };
        let (mut buttons, _) = self.panel(focus);
        buttons.update(scan);
        // A modal page that consumes this sweep also cancels a pending tap.
        #[cfg(feature = "browser")]
        let octave = self.octave.take();
        #[cfg(all(feature = "browser", any(target_os = "none", test)))]
        {
            use crate::hot_cues::Save;
            if self.cue_save.busy() {
                return self.suspend(router, scan);
            }
            #[cfg(feature = "led-lab")]
            let save = !self.lab.open && buttons[Id::Home].is_down();
            #[cfg(not(feature = "led-lab"))]
            let save = true;
            if save && buttons[Id::Save].pressed() && self.can_save() {
                self.cue_save = Save::Requested;
                return self.suspend(router, scan);
            }
        }
        #[cfg(feature = "led-lab")]
        if self.lab.route(&buttons, &turn) {
            return self.suspend(router, scan);
        }
        // Decide before HOME or GLO can dismiss the picker. A rescan
        // must never double as a controller retry in the same sweep.
        #[cfg(feature = "browser")]
        if !self.browser.open && buttons[Id::Arp].pressed() {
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
            return self.suspend(router, scan);
        }
        if buttons[Id::Env].available() {
            self.overview = buttons[Id::Env].is_on();
        }
        self.focus = focus;
        let fx = buttons[Id::Fx].pressed();
        let glo = buttons[Id::Glo].pressed();
        if fx || glo {
            #[cfg(feature = "browser")]
            {
                self.modes.implicit = false;
                if glo && self.browser.open {
                    // A controller can open the library over GLO. The
                    // first press reveals the panel even in that case.
                    self.browser.home();
                    self.bank = Bank::Mix;
                }
            }
            let page = if glo { Bank::Master } else { Bank::Fx };
            self.bank = if self.bank == page { Bank::Mix } else { page };
            self.eq_row = false;
        }
        let selection = turn(Encoder::Select);
        // Resolve the destination row before routing simultaneous knob
        // turns. The picker keeps SELECT for its entire closing sweep.
        if self.fx_visible() && selection != 0 {
            self.eq_row = selection > 0;
        }
        let mut layout = self.layout();
        // The chord has its own raw tap and recovery handlers. Even an
        // unlit partner cancels an individual tap on a one-way page.
        if scan.is_down(Button::OctaveDown) && scan.is_down(Button::OctaveUp) {
            layout.block(Button::OctaveDown);
            layout.block(Button::OctaveUp);
        }
        let sweep = router.route(&layout, scan);
        #[cfg(feature = "browser")]
        let browsing = self.browser.panel(
            &buttons,
            sweep.layer(Layer::Picker),
            selection,
            self.bank == Bank::Mix && !glo,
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
            #[cfg(feature = "browser")]
            let transposed = self.update_octaves(scan, octave);
            if self.bank == Bank::Mix {
                #[cfg(feature = "browser")]
                if !transposed && !fx && !glo && buttons[Id::Edit].available() {
                    self.edit_key(&buttons, turn(Encoder::Algorithm));
                }
            } else if self.bank == Bank::Fx {
                self.editor = route;
                let algorithm = turn(Encoder::Algorithm);
                #[cfg(feature = "browser")]
                if algorithm != 0 || buttons[Id::Sel].pressed() {
                    self.dismiss_fx_indicator();
                }
                self.fx.unit_mut(self.editor).algorithm(algorithm);
            }
        }

        let selected = &mut self.decks[self.focus];
        if buttons.rec().pressed() {
            #[cfg(feature = "browser")]
            self.cues[self.focus].cancel();
            selected.jump(0);
            selected.playing = false;
        } else if buttons.play().pressed() {
            #[cfg(feature = "browser")]
            {
                selected.playing = self.cues[self.focus].play(selected.playing);
            }
            #[cfg(not(feature = "browser"))]
            {
                selected.playing = !selected.playing;
            }
        }
        #[cfg(feature = "browser")]
        if buttons.play().pressed() || buttons.rec().pressed() {
            self.load_indicator[self.focus] = false;
            self.follow_transport();
        }
        if !browsing && !glo && buttons[Id::Sel].pressed() {
            if self.bank == Bank::Master {
                self.bypassed = buttons[Id::Sel].is_on();
            } else {
                self.fx.enable(self.editor, !self.edited_fx().enabled);
            }
        }

        // Recompute both platters from levels every sweep. Opposite keys
        // cancel, and releasing either restores the direction still held.
        let platters = sweep.layer(Layer::Decks);
        for (i, deck) in self.decks.iter_mut().enumerate() {
            let [back, forward] = WHITE[i];
            let [drag, push] = BLACK[i];
            let [back, forward, drag, push] =
                [back, forward, drag, push].map(|key| i8::from(platters.is_down(key)));
            let scrub = forward.saturating_sub(back);
            let nudge = push.saturating_sub(drag);
            #[cfg(feature = "browser")]
            if scrub != 0 || nudge != 0 {
                self.load_indicator[i] = false;
            }
            // REC can have started a seek earlier in this same sweep.
            if !deck.platter_ready() {
                deck.scrub = 0;
                deck.nudge = 0;
                continue;
            }
            deck.scrub = scrub;
            #[cfg(feature = "browser")]
            if deck.scrub != 0 {
                deck.beat_loop = None;
            }
            deck.nudge = nudge;
        }

        let home = buttons[Id::Home].is_down();
        #[cfg(feature = "browser")]
        let home = self.browser.diagnostics(home);
        self.diagnostics = !browsing && home;
        #[cfg(feature = "browser")]
        if !browsing && self.bank == Bank::Mix {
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
        self.knobs(&layout, turn, was_synced);
        if self.fx_visible() && !browsing && self.edited_fx().beat == Beat::Slicer {
            // A simultaneous K4 turn decides the editable prefix first.
            self.fx
                .unit_mut(self.editor)
                .edit_steps(sweep.layer(Layer::Fx));
        }
        if buttons[Id::Home].pressed() {
            self.bank = Bank::Mix;
            #[cfg(feature = "browser")]
            {
                self.modes.implicit = false;
            }
        }
    }

    #[cfg(feature = "browser")]
    fn dismiss_fx_indicator(&mut self) {
        if self.editor != Route::Master {
            self.load_indicator[self.insert_deck()] = false;
        }
    }

    /// One PWM sample per complete sweep, independent of LCD traffic.
    pub fn leds(&self, lights: &mut PanelLights, tick: u32) -> Leds {
        let mut leds = Leds::default();
        #[cfg(feature = "browser")]
        let tick = self.startup.lamp_tick(tick);
        let (buttons, platters) = self.panel(self.focus);
        lights.buttons.apply(&buttons, &mut leds, tick);
        let dim = lights.dim.sample();
        // The BSP fixes Animation::Dim independently of the pulse floor.
        // Use the piano's dim clock for every such binding on this sweep.
        for id in Id::ALL {
            if buttons[id].animation() == Some(fm1_controls::buttons::Animation::Dim) {
                leds.set(Button::from(id), dim);
            }
        }
        lights.half = !lights.half;
        if !platters {
            return leds;
        }
        #[cfg(feature = "browser")]
        if self.browser.open {
            let layout = self.layout();
            for key in [Button::OctaveDown, Button::OctaveUp] {
                leds.set(key, layout.owner(key) == Some(Layer::Picker));
            }
        }
        if self.fx_visible() {
            let fx = self.edited_fx();
            fx.light_steps(
                &mut leds,
                lights.steps[usize::from(self.editor.index())],
                dim,
                lights.half,
            );
        } else {
            for (i, deck) in self.decks.iter().enumerate() {
                if deck.platter_ready() {
                    let [back, forward] = WHITE[i];
                    leds.set(back, dim || deck.scrub < 0);
                    leds.set(forward, dim || deck.scrub > 0);
                    let [drag, push] = BLACK[i];
                    leds.set(drag, deck.nudge < 0);
                    leds.set(push, deck.nudge > 0);
                }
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

    #[cfg(feature = "browser")]
    #[test]
    fn load_indicators_follow_the_decks_addressed_by_the_panel() {
        let mut c = Controls::new();
        for i in 0..2 {
            assert!(c.load_usb(i));
            c.decks[i].usb_audio = crate::stream::State::Ready;
        }
        sweep(&mut c, &[Button::Glo], &[], &[(Presets, 1), (Knob1, 2)]);
        assert_eq!(c.load_indicator, [true, true], "focus and master");
        sweep(&mut c, &[Button::Home], &[], &[]);
        sweep(&mut c, &[Button::Play], &[], &[]);
        sweep(&mut c, &[Button::Play], &[], &[]);
        assert_eq!(c.load_indicator, [true, false]);
        assert!(c.load_usb(1));
        c.decks[1].usb_audio = crate::stream::State::Ready;
        sweep(&mut c, &[], &[], &[(Algorithm, 1), (Knob2, -1)]);
        assert_eq!(c.load_indicator, [false, false], "B key and A gain");
        assert!(c.load_usb(0));
        sweep(&mut c, &[], &[WHITE[0][0].midi_note()], &[]);
        assert_eq!(c.load_indicator, [false, false], "scrub while loading");
    }

    #[cfg(feature = "browser")]
    #[test]
    fn autosave_waits_for_both_decks_and_the_last_master_echo() {
        use crate::hot_cues::{Save, quiet};
        let mut c = Controls::new();
        assert!(!c.watch_cues());
        c.cue_save = Save::Dirty(1023);
        c.decks[1].playing = true;
        assert!(!c.watch_cues());
        assert_eq!(c.cue_save, Save::Dirty(0));
        c.decks[1].playing = false;
        assert!(c.watch_cues());
        let mut pcm = [[0; 2]; fm1_audio::OUTPUT_FRAMES];
        for _ in 0..1023 {
            c.cue_save = c.cue_save.observe(quiet(&pcm));
        }
        assert_eq!(c.cue_save, Save::Dirty(1023));
        assert_eq!(c.cue_save.edited(), Save::Dirty(0));
        pcm[127][1] = -256;
        assert_eq!(c.cue_save.observe(quiet(&pcm)), Save::Dirty(0));
        pcm[127][1] = 255;
        assert_eq!(c.cue_save.observe(quiet(&pcm)), Save::Requested);
        c.cue_save = Save::Failed;
        assert!(!c.watch_cues());
        assert_eq!(c.cue_save.edited().observe(true), Save::Failed);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn save_needs_a_stopped_transport_and_a_pending_change() {
        use crate::hot_cues::Save;
        let mut c = Controls::new();
        assert!(!c.can_save());
        c.cue_save = Save::Dirty(0);
        assert!(c.can_save());
        c.decks[1].playing = true;
        assert!(!c.can_save());
        c.decks[1].playing = false;
        c.decks[0].hold = true;
        assert!(!c.can_save());
        c.decks[0].hold = false;
        c.decks[1].usb_audio = crate::stream::State::Seeking;
        assert!(!c.can_save());
        c.decks[1].usb_audio = crate::stream::State::Ready;
        c.cue_save = Save::Failed;
        assert!(c.can_save());
        #[cfg(feature = "led-lab")]
        let keys = [Button::Home, Button::Save];
        #[cfg(not(feature = "led-lab"))]
        let keys = [Button::Save];
        sweep(&mut c, &keys, &[], &[]);
        assert_eq!(c.cue_save, Save::Requested);
        for state in [Save::Requested, Save::Muting, Save::Muted] {
            c.cue_save = state;
            assert!(c.buttons()[Id::Save].available());
            assert!(!c.buttons()[Id::Play].available());
            sweep(&mut c, &[Button::Play], &[], &[]);
            assert!(!c.decks[0].playing);
        }
    }

    #[test]
    fn select_changes_rows_without_moving_the_effect_or_the_crossfader() {
        for overview in [true, false] {
            let mut c = Controls::new();
            c.overview = overview;
            sweep(&mut c, &[Button::Fx], &[], &[]);
            assert!(!c.eq_row && !c.show_overview());
            assert!(!c.buttons()[Id::Env].available());
            let rack = c.fx;
            sweep(
                &mut c,
                &[Button::Env],
                &[],
                &[
                    (Select, 1),
                    (Knob1, -15),
                    (Knob2, 4),
                    (Knob3, 14),
                    (Knob4, 2),
                ],
            );
            assert!(c.eq_row && !c.show_overview());
            assert_eq!(c.fx, rack);
            assert_eq!(c.decks.map(|d| d.eq), [[-12, 4, 12], [0; 3]]);
            sweep(&mut c, &[], &[], &[(Presets, 1), (Knob1, 3)]);
            assert_eq!((c.editor, c.focus), (Route::B, 1));
            sweep(
                &mut c,
                &[Button::Sel],
                &[],
                &[(Presets, 1), (Algorithm, -1), (Knob3, -6)],
            );
            assert_eq!((c.editor, c.focus), (Route::Master, 1));
            assert_eq!(c.edited_fx().beat, Beat::Slicer);
            assert!(c.fx.master() && c.eq_row);
            assert_eq!(c.decks.map(|d| d.eq), [[-12, 4, 12], [3, 0, -6]]);
            sweep(&mut c, &[], &[], &[(Select, -1), (Knob4, 2)]);
            assert!(!c.eq_row);
            assert_eq!(c.edited_fx().division, 5);
            assert_eq!(c.decks[1].eq, [3, 0, -6]);
            #[cfg(feature = "browser")]
            assert_eq!(c.crossfader, 64);
            sweep(&mut c, &[Button::Home], &[], &[]);
            assert_eq!(c.bank, Bank::Mix);
            assert_eq!(c.show_overview(), overview);
            assert!(c.buttons()[Id::Env].available());
            sweep(&mut c, &[Button::Fx], &[], &[(Select, 1)]);
            assert!(c.eq_row);
            sweep(&mut c, &[Button::Fx], &[], &[]);
            assert_eq!(c.show_overview(), overview);
            sweep(&mut c, &[Button::Fx], &[], &[]);
            assert!(!c.eq_row);
        }
    }

    #[test]
    fn overview_toggles_once_per_press_and_stays_available() {
        let mut router = PanelRouter::new();
        let mut c = Controls::new();
        let env = [Button::Env.into()];
        c.scan(&mut router, &Scan::from_switches(&[], &env));
        c.scan(&mut router, &Scan::from_switches(&env, &env));
        assert!(!c.overview);
        assert!(c.buttons()[Id::Env].available());
        c.scan(&mut router, &Scan::from_switches(&env, &[]));
        c.scan(&mut router, &Scan::from_switches(&[], &env));
        assert!(c.overview);
        assert!(c.buttons()[Id::Env].is_on());
    }

    #[test]
    fn master_drive_is_opt_in_and_survives_page_changes_and_comparisons() {
        use fm1_controls::buttons::Animation;
        let mut c = Controls::new();
        let mut lights = PanelLights::default();
        c.fx.enable(Route::Master, true);
        let original = c;
        assert_eq!(c.master_drive(), 0);
        sweep(&mut c, &[Button::Glo], &[], &[]);
        assert_eq!(c.bank, Bank::Master);
        assert!(c.overview);
        assert_eq!(c.master_drive(), 0);
        assert!(!c.buttons()[Id::Sel].available());
        assert!(!c.leds(&mut lights, 0).is_on(Button::Sel));
        assert_eq!(
            c.buttons()[Id::Glo].animation(),
            Some(Animation::Blink(Rate::Slow))
        );
        assert_eq!(
            c.buttons()[Id::Fx].animation(),
            Some(Animation::Blink(Rate::Slow))
        );

        // K1 alone drives the bus. The other edits cannot leak into the
        // decks, effects, or crossfader even when received in one sweep.
        sweep(
            &mut c,
            &[Button::Env],
            &[],
            &[
                (Knob1, 6),
                (Knob2, -1),
                (Knob3, 1),
                (Knob4, 10),
                (Select, 1),
                (Algorithm, -1),
            ],
        );
        assert_eq!(c.master_drive(), 6);
        assert!(!c.overview);
        assert!(c.leds(&mut lights, 0).is_on(Button::Sel));
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert_eq!(c.buttons()[Id::Sel].animation(), Some(Animation::Dim));
        let lit = (0..10).filter(|_| c.leds(&mut lights, 0).is_on(Button::Sel));
        assert_eq!(lit.count(), 2);
        assert_eq!((c.programmed_drive(), c.master_drive()), (6, 0));
        sweep(&mut c, &[Button::Fx], &[], &[]);
        assert_eq!(c.bank, Bank::Fx);
        sweep(&mut c, &[Button::Glo], &[], &[]);
        assert_eq!(c.master_drive(), 0);
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert_eq!(c.master_drive(), 6);
        sweep(&mut c, &[], &[], &[(Knob1, i8::MAX)]);
        assert_eq!(c.master_drive(), 12);
        let dark = (0..256).find(|&t| !c.leds(&mut lights, t).is_on(Button::Glo));
        assert!(dark.is_some());
        sweep(&mut c, &[Button::Glo], &[], &[]);
        assert_eq!(c.bank, Bank::Mix);
        assert_eq!(c.master_drive(), 12);
        sweep(&mut c, &[Button::Glo], &[], &[(Knob1, i8::MIN)]);
        assert_eq!(c.master_drive(), 0);
        sweep(&mut c, &[Button::Home], &[], &[]);
        assert_eq!(c.bank, Bank::Mix);
        assert_eq!(c.decks, original.decks);
        assert_eq!(c.fx, original.fx);
        assert_eq!(c.editor, original.editor);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn controller_browser_cannot_edit_or_hide_the_limiter_on_a_glo_press() {
        let mut c = Controls::new();
        sweep(&mut c, &[Button::Glo], &[], &[(Knob1, 6)]);
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert!(c.buttons()[Id::Sel].is_on());
        c.browser.browse(1);
        assert!(!c.buttons()[Id::Sel].is_on());
        sweep(&mut c, &[], &[], &[(Knob1, 5)]);
        sweep(&mut c, &[Button::Glo, Button::Sel], &[], &[]);
        assert!(!c.browser.open);
        assert_eq!(c.browser.pop(), None);
        assert_eq!(c.bank, Bank::Master);
        assert_eq!((c.programmed_drive(), c.master_drive()), (6, 0));
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert_eq!(c.master_drive(), 6);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn arp_rescans_inside_the_picker_and_retries_pairing_only_outside() {
        let mut c = Controls::new();
        c.pairing_failed = true;
        sweep(&mut c, &[Button::Env, Button::Sel], &[], &[]);
        assert!(c.browser.open && !c.overview);
        sweep(&mut c, &[Button::Arp], &[], &[]);
        assert_eq!(c.browser.pop(), Some(crate::browser::Command::Rescan));
        sweep(&mut c, &[Button::Home, Button::Arp], &[], &[]);
        assert_eq!(c.retry, 0);
        assert!(c.buttons()[Id::Arp].available());
        assert!(c.leds(&mut PanelLights::default(), 0).is_on(Button::Arp));
        sweep(&mut c, &[Button::Arp], &[], &[]);
        assert_eq!(c.retry, 1);
        assert!(!c.buttons()[Id::Arp].available());
        assert!(!c.overview);
        sweep(&mut c, &[Button::Env, Button::Arp], &[], &[]);
        assert!(c.overview);
        assert_eq!(c.retry, 1);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn select_moves_the_shared_crossfader_independently_of_lfo() {
        let mut c = Controls::new();
        for (ticks, position, gains) in [
            (-8, 0, [128, 0]),
            (8, 64, [128, 128]),
            (8, 127, [0, 128]),
            (-8, 64, [128, 128]),
        ] {
            sweep(&mut c, &[], &[], &[(Select, ticks)]);
            assert_eq!(c.crossfader, position);
            assert_eq!(c.focus, 0);
            assert_eq!(c.decks.map(|d| d.cross), gains);
            assert!(!c.buttons()[Id::Lfo].available());
        }

        crate::controller::crossfade(&mut c, 37);
        sweep(&mut c, &[Button::Fx], &[], &[(Select, 1), (Presets, 1)]);
        assert_eq!(c.bank, Bank::Fx);
        assert_eq!((c.crossfader, c.focus, c.editor), (37, 1, Route::B));
        sweep(&mut c, &[Button::Fx], &[], &[]);
        sweep(&mut c, &[Button::Lfo], &[], &[(Select, -1)]);
        assert_eq!(c.crossfader, 29);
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
        assert_eq!(c.decks[0].fx_tempo().1, 12_825 * 975);
        assert_eq!(c.decks[1].fx_tempo().1, 13_017_375);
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
        assert_eq!(c.decks.map(|d| d.fx_tempo().1), [13_017_375; 2]);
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
        assert_eq!(c.decks[1].fx_tempo(), (12_960, 12_960_000));
        c.decks[1].jump(1024);
        assert!(c.sync_active());
        assert!(!c.load_usb(0));
        assert!(c.sync_active());
        assert!(c.load_usb(1));
        assert_eq!(c.decks[1].fx_tempo(), (12_800, 12_800_000));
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

    #[cfg(feature = "browser")]
    #[test]
    fn lfo_uses_the_destination_toggle_and_never_moves_the_crossfader() {
        let mut router = PanelRouter::new();
        use crate::stream::State;
        use fm1_controls::buttons::Animation;
        use wavegraph_media::key::Key;
        let mut c = Controls::new();
        let mut lights = PanelLights::default();
        assert!(!c.buttons()[Id::Lfo].available());
        for i in 0..2 {
            assert!(c.load_usb(i));
            c.decks[i].usb_audio = State::Ready;
        }
        assert!(!c.buttons()[Id::Lfo].available());
        crate::controller::crossfade(&mut c, 37);
        c.keys = [Key::from_label("8B"), Key::from_label("3A")];
        c.decks[1].semitones = 1;
        let reference = c.decks[1];
        assert_eq!(c.focus, 1);
        // B flat minor raised one semitone is B minor (10A). Match
        // C major to D major (10B), even on the focus-change sweep.
        sweep(&mut c, &[Button::Lfo], &[], &[(Presets, -1)]);
        assert_eq!(c.focus, 0);
        assert_eq!(c.decks[0].semitones, 2);
        assert_eq!(c.decks[1], reference);
        assert_eq!(c.crossfader, 37);
        assert!(c.buttons()[Id::Lfo].is_on());
        assert_eq!(
            c.buttons()[Id::Lfo].animation(),
            Some(Animation::Blink(Rate::Slow))
        );
        let held = [Button::Lfo.into()];
        c.scan(&mut router, &Scan::from_switches(&held, &held));
        assert_eq!(c.decks[0].semitones, 2);
        for tick in 0..128 {
            assert_eq!(c.leds(&mut lights, tick).is_on(Button::Lfo), tick < 64);
        }

        // A press during the dark half still resets a matched deck,
        // even when the previous focus had its own disengaged toggle.
        sweep(&mut c, &[], &[], &[(Presets, 1)]);
        assert!(!c.buttons()[Id::Lfo].is_on());
        assert!(c.leds(&mut lights, 127).is_on(Button::Lfo));
        sweep(&mut c, &[Button::Lfo], &[], &[(Presets, -1), (Select, 1)]);
        assert_eq!(c.decks[0].semitones, 0);
        assert_eq!(c.crossfader, 45);
        assert!(!c.buttons()[Id::Lfo].is_on());
        assert_eq!(c.buttons()[Id::Lfo].animation(), Some(Animation::Steady));
    }

    #[cfg(feature = "browser")]
    #[test]
    fn key_sync_is_a_snapshot_and_respects_the_active_page() {
        use crate::stream::State;
        use wavegraph_media::key::Key;
        let mut c = Controls::new();
        for i in 0..2 {
            assert!(c.load_usb(i));
            c.decks[i].usb_audio = State::Ready;
        }
        c.focus = 0;
        c.keys = [Key::from_label("8B"), Key::from_label("11A")];
        assert!(!c.buttons()[Id::Lfo].available());
        c.keys[1] = Key::from_label("10A");
        c.decks[1].key_lock = false;
        assert!(!c.buttons()[Id::Lfo].available());
        c.decks[1].key_lock = true;
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert!(!c.buttons()[Id::Lfo].available());
        sweep(&mut c, &[Button::Home], &[], &[]);
        sweep(&mut c, &[Button::Fx], &[], &[]);
        assert!(!c.buttons()[Id::Lfo].available());
        sweep(&mut c, &[Button::Fx, Button::Lfo], &[], &[]);
        assert_eq!(c.decks[0].semitones, 0);
        sweep(&mut c, &[Button::Lfo], &[], &[]);
        c.keys[1] = None;
        assert_eq!(c.decks[0].semitones, 2);
        assert!(c.buttons()[Id::Lfo].is_on());
        sweep(&mut c, &[Button::Lfo], &[], &[]);
        assert_eq!(c.decks[0].semitones, 0);
        c.keys[1] = Key::from_label("10A");
        sweep(&mut c, &[Button::Lfo], &[], &[]);
        sweep(&mut c, &[], &[], &[(Algorithm, -1)]);
        assert_eq!(c.decks[0].semitones, 1);
        assert!(!c.buttons()[Id::Lfo].is_on());
        sweep(&mut c, &[Button::Lfo], &[], &[]);
        assert!(c.load_usb(0));
        assert!(!c.key_synced[0]);
        assert_eq!(c.keys[0], None);
        assert!(!c.buttons()[Id::Lfo].available());
        c.key_fault = true;
        c.keys[0] = Key::from_label("8B");
        c.decks[0].usb_audio = State::Ready;
        assert!(!c.buttons()[Id::Lfo].available());
    }

    #[cfg(feature = "browser")]
    #[test]
    fn key_lock_follows_focus_and_leaves_both_tempo_knobs_live() {
        let mut router = PanelRouter::new();
        use crate::stream::State;
        use fm1_controls::buttons::Animation;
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
        let mut lights = PanelLights::default();
        assert!(c.leds(&mut lights, 0).is_on(Button::Edit));
        // Holding a toggle across a scan never retriggers it.
        let held = [Button::Edit.into()];
        c.scan(&mut router, &Scan::from_switches(&held, &held));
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
        let mut lights = PanelLights::default();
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

    #[cfg(feature = "browser")]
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
        assert_eq!(c.edited_fx().beat, Beat::Spiral);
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
    fn recovery_retries_while_held_and_never_applies_a_musical_tap() {
        let mut router = PanelRouter::new();
        use Button::{OctaveDown, OctaveUp};
        let mut c = Controls::new();
        #[cfg(feature = "browser")]
        {
            assert!(c.load_usb(0));
            c.decks[0].usb_audio = crate::stream::State::Ready;
            c.decks[0].semitones = 2;
        }
        let original = c.decks;
        let delay = 2 * fm1::time::Timers::CRYSTAL_HZ;
        let mut recovery = fm1_controls::TapHold::new(delay);
        let both = [OctaveDown.into(), OctaveUp.into()];
        let single = &both[..1];
        // Cross the TIMER4 wrap with a full service queue. Recovery must
        // still be available on the next sweep when the queue drains.
        let start = u32::MAX - 100;
        let mut poll = |before: &[Switch], after: &[Switch], elapsed| {
            let scan = Scan::from_switches(before, after);
            c.scan_panel(
                &mut router,
                &scan,
                &mut recovery,
                start.wrapping_add(elapsed),
            )
        };
        assert!(!poll(&[], &both, 0));
        assert!(!poll(&both, &both, delay - 1));
        assert!(poll(&both, &both, delay));
        assert!(poll(&both, &both, delay + 1));
        assert!(!poll(&both, single, delay + 2));
        assert!(!poll(single, &[], delay + 3));
        assert_eq!(c.decks, original);
    }

    #[test]
    fn scrub_keys_share_one_dim_clock_and_brighten_in_the_active_direction() {
        let mut c = Controls::new();
        let mut lights = PanelLights::default();
        let mut dim = DimPwm::default();
        for (notes, bright) in [
            (&[][..], [false; 4]),
            (&[53, 79], [true, false, false, true]),
            (&[53, 55, 77, 79], [false; 4]),
            (&[55, 77], [false, true, true, false]),
            (&[], [false; 4]),
        ] {
            sweep(&mut c, &[], notes, &[]);
            for _ in 0..12 {
                let leds = c.leds(&mut lights, 0);
                let idle = dim.sample();
                let actual = [0, 1, 14, 15].map(|i| leds.is_on(PianoKey::WHITE[i]));
                assert_eq!(actual, bright.map(|active| active || idle));
                assert!(PianoKey::WHITE[2..14].iter().all(|&key| !leds.is_on(key)));
                assert!(PianoKey::BLACK.iter().all(|&key| !leds.is_on(key)));
            }
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn panel_only_scrub_lights_follow_readiness_on_each_deck() {
        use crate::{radio::LinkState, stream::State};

        let mut c = Controls::boot();
        let mut lights = PanelLights::default();
        let mut duty = |c: &Controls| {
            let mut lit = [0_u8; 4];
            for _ in 0..5 {
                let leds = c.leds(&mut lights, 0);
                for (i, key) in WHITE.into_iter().flatten().enumerate() {
                    lit[i] = lit[i].saturating_add(u8::from(leds.is_on(key)));
                }
            }
            lit
        };
        assert_eq!(duty(&c), [0; 4]);
        c.startup.mount(true);
        c.check_startup(0, LinkState::Scanning, false);
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert_eq!(duty(&c), [0; 4]);
        assert!(c.load_usb(0));
        sweep(&mut c, &[], &[53, 79], &[]);
        assert_eq!(duty(&c), [0; 4]);
        assert_eq!((c.decks[0].scrub, c.decks[1].scrub), (0, 0));

        c.decks[0].usb_audio = State::Ready;
        sweep(&mut c, &[Button::Sel], &[], &[(Presets, 1)]);
        assert!(c.browser.open && c.focus == 1);
        assert_eq!(duty(&c), [1, 1, 0, 0]);
        assert!(c.load_usb(1));
        c.decks[1].usb_audio = State::Ready;
        sweep(&mut c, &[Button::Home], &[53, 79], &[]);
        assert_eq!(duty(&c), [5, 1, 1, 5]);
        assert_eq!((c.decks[0].scrub, c.decks[1].scrub), (-1, 1));

        // REC changes readiness before the keys are sampled in this sweep.
        sweep(&mut c, &[Button::Rec], &[79], &[]);
        assert_eq!(c.decks[1].usb_audio, State::Seeking);
        assert_eq!(c.decks[1].scrub, 0);
        assert_eq!(duty(&c), [1, 1, 0, 0]);
        c.decks[0].usb_audio = State::Failed;
        c.decks[1].usb_audio = State::Ready;
        assert_eq!(duty(&c), [0, 0, 1, 1]);
        c.cue_save = crate::hot_cues::Save::Requested;
        assert_eq!(duty(&c), [0; 4]);
    }

    #[test]
    fn both_platters_are_live_independent_of_focus_and_transport() {
        let mut router = PanelRouter::new();
        let mut c = Controls::new();
        sweep(&mut c, &[Button::Play], &[53, 78], &[]);
        assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (-1, 1));
        let mut lights = PanelLights::default();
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
        c.scan(&mut router, &Scan::default());
        assert!(c.decks.iter().all(|d| (d.nudge, d.scrub) == (0, 0)));
    }

    #[test]
    fn presets_routes_transport_and_effects_on_the_same_sweep() {
        let mut router = PanelRouter::new();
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
            &[(Presets, 1), (Algorithm, -1), (Knob1, -4)],
        );
        sweep(&mut c, &[], &[], &[(Algorithm, 1)]);
        sweep(&mut c, &[], &[], &[(Knob2, 2), (Knob3, -2), (Knob4, 4)]);
        sweep(&mut c, &[], &[], &[(Algorithm, 1)]);
        assert_eq!(c.focus, 1);
        let fx = c.edited_fx();
        assert_eq!(fx.route, Route::B);
        assert_eq!(fx.beat, Beat::Spiral);
        assert_eq!((fx.enabled, fx.division, fx.depth), (true, 5, 25));
        assert_eq!(c.decks.map(|d| d.amount), [0, -8]);
        assert_eq!(c.decks.map(|d| d.other_amount), [0, 4]);
        assert!(c.buttons()[Id::Sel].available());

        let live = c.decks;
        sweep(&mut c, &[Button::Fx, Button::Env, Button::Home], &[], &[]);
        assert_eq!(c.bank, Bank::Mix);
        assert!(c.diagnostics);
        assert!(c.buttons()[Id::Env].available());
        assert!(c.buttons()[Id::Env].is_on());
        c.scan(&mut router, &Scan::default());
        assert!(!c.diagnostics);
        assert_eq!(c.decks, live);
    }

    #[test]
    fn fx_lamp_tracks_beat_fx_across_strips_and_pages() {
        use fm1_controls::buttons::Animation;

        let mut c = Controls::new();
        let mut lights = PanelLights::default();
        let mut lit = |c: &Controls, tick| c.leds(&mut lights, tick).is_on(Button::Fx);

        // Opening the editor and turning up both inserts leaves Beat FX off.
        sweep(&mut c, &[Button::Fx], &[], &[(Knob1, 4), (Knob2, 5)]);
        for tick in 0..128 {
            assert!(lit(&c, tick));
        }
        sweep(&mut c, &[Button::Sel], &[], &[]);
        sweep(&mut c, &[], &[], &[(Presets, 1)]);
        assert!(c.fx.unit(Route::A).enabled);
        assert!(!c.edited_fx().enabled);
        assert_eq!(c.buttons()[Id::Sel].animation(), Some(Animation::Dim));
        for tick in 0..128 {
            assert_eq!(lit(&c, tick), tick < 64);
        }

        // The dark half still accepts FX. Closing the panel keeps A live.
        assert!(!lit(&c, 127));
        sweep(&mut c, &[Button::Fx], &[], &[]);
        assert_eq!(c.bank, Bank::Mix);
        assert!(!lit(&c, 127));
        #[cfg(feature = "browser")]
        {
            sweep(&mut c, &[Button::Sel], &[], &[]);
            assert!(c.browser.open);
            assert!(!lit(&c, 127));
            sweep(&mut c, &[Button::Home], &[], &[]);
        }

        // Enable B, then bypass A. Only bypassing B restores steady light.
        sweep(&mut c, &[Button::Fx, Button::Sel], &[], &[]);
        sweep(&mut c, &[Button::Sel], &[], &[(Presets, -1)]);
        assert!(!c.fx.unit(Route::A).enabled && c.fx.unit(Route::B).enabled);
        assert!(!lit(&c, 127));
        sweep(&mut c, &[Button::Sel], &[], &[(Presets, 1)]);
        assert!(lit(&c, 127));
    }

    #[test]
    fn four_direct_controls_follow_the_editor_without_reassigning_the_controller() {
        let mut c = Controls::new();
        for route in [Route::A, Route::B, Route::Master] {
            assert_eq!(crate::division_label(c.fx.unit(route).division), "1");
        }
        sweep(&mut c, &[Button::Fx], &[], &[]);
        assert!(!c.buttons()[Id::Edit].available());
        let turns = [(Knob1, -3), (Knob2, 9), (Knob3, 1), (Knob4, 2)];
        sweep(&mut c, &[], &[], &turns);
        let a = c.decks[0];
        assert_eq!(a.insert_amount(Channel::Filter), -6);
        assert_eq!(a.insert_amount(Channel::Reverb), 18);
        assert_eq!((c.edited_fx().depth, c.edited_fx().division), (40, 5));
        assert!(!c.edited_fx().enabled);
        sweep(&mut c, &[], &[], &[(Presets, 1), (Knob1, 3), (Knob2, 1)]);
        assert_eq!(c.editor, Route::B);
        assert_eq!(c.decks[0], a);
        assert_eq!(c.decks[1].insert_amount(Channel::Filter), 6);
        assert_eq!(c.decks[1].insert_amount(Channel::Reverb), 2);

        // Master has no inserts. Its first two knobs follow PRESETS.
        sweep(&mut c, &[], &[], &[(Presets, 1), (Knob2, 1)]);
        assert_eq!(c.editor, Route::Master);
        assert_eq!(c.decks[0], a);
        assert_eq!(c.decks[1].insert_amount(Channel::Reverb), 4);
    }

    #[test]
    fn filter_crosses_dry_even_after_an_odd_midi_value() {
        let mut d = Settings::new();
        for (value, step) in [(-1, 1), (1, -1)] {
            d.amount = value;
            d.inserts(0, 0);
            assert_eq!(d.amount, value);
            d.inserts(step, 0);
            assert_eq!(d.amount, 0);
        }
    }

    #[test]
    fn master_route_is_independent_of_transport_and_algorithm() {
        let mut c = Controls::new();
        sweep(&mut c, &[], &[], &[(Presets, 1)]);
        sweep(
            &mut c,
            &[Button::Fx, Button::Play],
            &[],
            &[(Presets, 7), (Algorithm, -1)],
        );
        assert_eq!((c.focus, c.decks[1].playing), (1, true));
        assert_eq!(
            (c.editor, c.edited_fx().beat),
            (Route::Master, Beat::Slicer)
        );
        sweep(
            &mut c,
            &[],
            &[],
            &[(Presets, -1), (Algorithm, 1), (Knob4, -1), (Knob3, 2)],
        );
        let b = c.edited_fx();
        assert_eq!(
            (b.route, b.beat, b.division, b.depth),
            (Route::B, Beat::Spiral, 2, 45)
        );
        sweep(
            &mut c,
            &[Button::Sel],
            &[],
            &[(Presets, -7), (Algorithm, 2)],
        );
        assert_eq!(
            (c.edited_fx().enabled, c.editor, c.edited_fx().beat),
            (true, Route::A, Beat::Flanger)
        );
        assert_eq!(c.focus, 0);
        sweep(&mut c, &[Button::Fx], &[], &[]);
        sweep(&mut c, &[], &[], &[(Presets, -1)]);
        assert_eq!((c.focus, c.editor), (0, Route::A));
        assert_eq!(c.fx.unit(Route::B), b);
        assert_eq!(c.fx.unit(Route::Master).beat, Beat::Slicer);
    }

    #[test]
    fn selecting_an_editor_leaves_both_units_live_until_master_is_enabled() {
        let mut c = Controls::new();
        sweep(&mut c, &[Button::Fx, Button::Sel], &[], &[(Knob3, 3)]);
        sweep(
            &mut c,
            &[Button::Sel],
            &[],
            &[(Presets, 1), (Algorithm, 2), (Knob4, 2)],
        );
        let [a, b] = Route::DECKS.map(|r| c.fx.unit(r));
        assert!(a.enabled && b.enabled && !c.fx.master());
        assert_eq!((a.depth, a.division, a.beat), (50, 3, Beat::Echo));
        assert_eq!((b.depth, b.division, b.beat), (35, 5, Beat::Flanger));
        let live = c.fx;
        sweep(&mut c, &[], &[], &[(Presets, 1)]);
        assert_eq!(c.editor, Route::Master);
        assert_eq!(c.fx, live);
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert!(c.fx.master());
        assert!(Route::DECKS.iter().all(|&r| !c.fx.unit(r).enabled));
        sweep(&mut c, &[Button::Sel], &[], &[(Presets, -1)]);
        assert!(!c.fx.master());
        assert!(!c.fx.unit(Route::A).enabled);
        assert_eq!(c.edited_fx(), b);
        sweep(&mut c, &[], &[], &[(Algorithm, -1)]);
        assert_eq!(
            (c.edited_fx().beat, c.edited_fx().division),
            (Beat::Spiral, 5)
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
        assert_eq!(c.decks[0].insert_amount(Channel::Filter), -50);
        assert_eq!(c.decks[0].insert_amount(Channel::Reverb), 100);
        assert_eq!((c.decks[1].amount, c.decks[1].other_amount), (0, 0));
        assert_eq!((c.edited_fx().division, c.edited_fx().depth), (5, 0));
        assert_eq!(crate::division_label(c.edited_fx().division), "4");
        sweep(&mut c, &[], &[], &[(Algorithm, 2)]);
        assert_eq!(c.edited_fx().beat, Beat::Flanger);
        assert_eq!(c.edited_fx().division, 5);
        sweep(&mut c, &[], &[], &[(Knob4, 1)]);
        assert_eq!(crate::division_label(c.edited_fx().division), "8");
        sweep(&mut c, &[], &[], &[(Knob4, i8::MAX)]);
        assert_eq!(c.edited_fx().division, 7);
        assert_eq!(crate::division_label(c.edited_fx().division), "16");
        sweep(&mut c, &[], &[], &[(Algorithm, 1)]);
        assert_eq!(c.edited_fx().beat, Beat::Slicer);
        assert_eq!(c.edited_fx().division, 5);
        sweep(&mut c, &[], &[], &[(Knob4, i8::MIN)]);
        assert_eq!(crate::division_label(c.edited_fx().division), "1/8");
        sweep(&mut c, &[], &[], &[(Knob1, 25), (Knob2, -50)]);
        assert_eq!(c.decks.map(|d| (d.amount, d.other_amount)), [(0, 0); 2]);
    }
}
