//! Channel selection and page navigation for the FM-1 panel.

use fm1_controls::{
    Button, Gesture, Leds, PianoKey, PlayColor, PlayLedState, TapHold,
    buttons::{
        Animation, Beat, ButtonGroup, ButtonLights, FunctionButtonId as Id, FunctionButtons,
        LightTime, Rate, Recording,
    },
};
use wavegraph_fm1_core::lamps::{DimPwm, PLAY_FLOOR};
use wavegraph_sequencer::track::{InstanceCounter, InstrumentId, TrackId};
use wavegraph_voices::{Chord, VoiceMode};

use crate::{
    bass::{Control, Knob, PresetSelection, presets::PRESETS},
    fx::{BeatEffect, Device, FilterPick, INSERT_SLOTS, InsertKind},
    instrument::Part,
    keys::Piano,
    sequencer::{SeqPage, Sequencer, pattern::Slot, save::SaveStatus},
    visualizer::{Scene, Tuning},
};

pub(super) const CHANNELS: usize = 4;

/// The BSP keeps OCT separate from the function buttons so the recovery
/// chord remains available, even on a page with two dark arrows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Octaves {
    Pitch,
    Pages { previous: bool, next: bool },
}

impl Octaves {
    #[cfg_attr(target_os = "none", inline(never))]
    fn bind(nav: &Navigation, seq: &Sequencer, quick_mix: bool, house: bool) -> Self {
        if quick_mix {
            return Self::Pitch;
        }
        let (page, count) = match nav.view {
            View::Fx => (0, 2),
            View::BeatFx(_) => (1, 2),
            View::Sequencer if matches!(seq.page, Some(SeqPage::Pattern | SeqPage::Step)) => {
                // The running bank follows the sounding clip. STEP always
                // owns its edit bar, even when a different clip is playing.
                if seq.save == SaveStatus::Saving
                    || (seq.page == Some(SeqPage::Pattern) && seq.transport.playing())
                {
                    return Self::Pages {
                        previous: false,
                        next: false,
                    };
                }
                let part = nav.part();
                let bars = seq
                    .slot(seq.channel, part)
                    .factory_clip(part, seq.channel, house)
                    .bars;
                (seq.bar.checked_rem(bars).unwrap_or(0), bars)
            }
            _ => return Self::Pitch,
        };
        Self::Pages {
            previous: page > 0,
            next: page.saturating_add(1) < count,
        }
    }

    fn lights(self, tick: u32, octave: i8) -> (bool, bool) {
        match self {
            Self::Pages { previous, next } => (previous, next),
            Self::Pitch => {
                // Equal halves of 64, 32, or 16 ticks at 100 Hz.
                let half_period = 128_u32 >> octave.unsigned_abs().min(3);
                let lit = tick & half_period == 0;
                (octave >= 0 || lit, octave <= 0 || lit)
            }
        }
    }
}

/// The binding owns input and visibility. Navigation, transport, and the
/// mixer already own the musical state, so none of these buttons toggles
/// a second latch. Keep the PWM phase across every page transition.
pub(super) struct Buttons {
    pub(super) actions: FunctionButtons,
    lights: ButtonLights,
    octaves: Octaves,
    fx: TapHold<Channel>,
}

/// A stalled producer may leave the scanner with the dark sweep of a
/// PLAY pulse. Repeat the image at its bound color until updates resume.
/// An unavailable transport stays dark on both channels.
pub(super) struct Lamps {
    pub(super) leds: Leds,
    steady_play: PlayLedState,
    dim_sel: bool,
}

impl Lamps {
    #[inline]
    pub(super) fn advance(&mut self, next: Option<Self>, dim: &mut DimPwm) {
        if let Some(image) = next {
            *self = image;
        } else {
            self.leds.set_play(self.steady_play);
        }

        // Only the scanner knows how many sweeps actually reached the
        // panel. Clock dim SEL here, including repeated or skipped images.
        // Leave steady light and both halves of the solo blink untouched.
        if self.dim_sel {
            self.leds.set(Button::Sel, dim.sample());
        }
    }
}

impl Buttons {
    pub(super) fn new() -> Self {
        let mut actions = FunctionButtons::new();
        // HOME (JAM or Back) and SEQ are always available. The piano
        // roll identifies the active sequence without modulating SEQ.
        actions.register(Id::Home);
        actions.register(Id::Seq);
        Self {
            actions,
            octaves: Octaves::Pitch,
            fx: TapHold::new(60),
            lights: ButtonLights::with_floor(PLAY_FLOOR).expect("valid PLAY floor"),
        }
    }

    pub(super) fn home_tap(
        &self,
        home: &mut TapHold,
        scan: &fm1_controls::Scan,
        tick: u32,
    ) -> bool {
        // Another gesture owns its action. Held notes may keep ringing under the guide.
        let interrupted = Id::ALL
            .into_iter()
            .any(|id| id != Id::Home && self.actions[id].is_down())
            || scan.is_down(Button::OctaveDown)
            || scan.is_down(Button::OctaveUp)
            || scan.any_encoder_turned()
            || scan.pressed_keys().next().is_some();
        if interrupted {
            home.cancel();
            false
        } else {
            home.update_scan(Some(()), Button::Home, scan, tick) == Some(Gesture::Tap)
        }
    }

    pub(super) fn cancel_fx(&mut self) {
        self.fx.cancel();
    }

    /// On a scope a tap opens Beat FX or closes the visualizer. A 600 ms
    /// hold owns its release, so it cannot also execute the tap.
    pub(super) fn page_press(&mut self, nav: &Navigation, tick: u32) -> Option<PageButton> {
        let scope = nav.view == View::Scope && nav.instrument_swap.is_none();
        let fx = self.actions[Id::Fx];
        let target = scope.then_some(nav.focus);
        let gesture = self.fx.update(target, fx.pressed(), fx.is_down(), tick);
        if self.actions[Id::Glo].is_down() {
            // The GLO + FX chord owns both releases in either order.
            self.cancel_fx();
        } else if let Some(action) = gesture {
            return Some(match action {
                Gesture::Tap => PageButton::Fx,
                Gesture::Hold => PageButton::Visual,
            });
        }
        let page = [
            (Id::Env, PageButton::Env),
            (Id::Lfo, PageButton::Lfo),
            (Id::Arp, PageButton::Arp),
            (Id::Seq, PageButton::Seq),
        ]
        .into_iter()
        .find(|(id, _)| self.actions[*id].pressed())
        .map(|(_, page)| page);
        if page.is_some() || self.actions[Id::Edit].pressed() || self.actions[Id::Rec].pressed() {
            self.cancel_fx();
        }
        page
    }

    /// Bind only actions this page can consume. Keep the original scan
    /// even for hidden labels so holding one across a page change cannot
    /// synthesize a second press.
    #[cfg_attr(target_os = "none", inline(never))]
    pub(super) fn bind(
        &mut self,
        nav: &Navigation,
        seq: &Sequencer,
        quick_mix: bool,
        sel_setting: Option<bool>,
        recording: Recording,
        house: bool,
    ) {
        self.octaves = Octaves::bind(nav, seq, quick_mix, house);
        let layer = nav.layer(quick_mix);
        let actions = &mut self.actions;
        let master = matches!(nav.view, View::MasterFx(_));
        let solo = (quick_mix || nav.view.has_solo_button()) && nav.solo == Some(nav.focus);
        for (id, active) in [
            (Id::Glo, quick_mix || nav.view.is_mixer() || master),
            (Id::Fx, nav.view.is_fx_bank() || master || layer.patterns()),
            (Id::Env, nav.view == View::Envelope),
            (Id::Lfo, nav.view == View::Lfo),
            (Id::Arp, nav.view == View::Arp),
        ] {
            *actions.register(id) = if active {
                Animation::Blink(Rate::Slow)
            } else {
                Animation::Steady
            };
        }

        // An enabled pattern is the normal startup state. Only a solo on
        // the focused channel should ask for attention. Keep SEL bound
        // even during the dark sweeps so a tap can re-enable the pattern.
        *actions.register(Id::Sel) = if solo {
            Animation::Blink(Rate::Fast)
        } else if sel_setting == Some(false) {
            Animation::Dim
        } else {
            Animation::Steady
        };

        let saving = seq.save == SaveStatus::Saving;
        let edit = match nav.view {
            View::Envelope | View::Lfo | View::Arp => false,
            View::Sequencer => !saving && !matches!(seq.page, Some(SeqPage::Jam | SeqPage::Take)),
            _ => true,
        };
        if edit {
            let active = layer == Layer::VisualEdit
                || nav.instrument_swap.is_some()
                || matches!(seq.page, Some(SeqPage::Step | SeqPage::Generate))
                || matches!(
                    nav.view,
                    View::VoiceMode | View::SampleEdit | View::BeatFx(_)
                );
            *actions.register(Id::Edit) = if active {
                Animation::Blink(Rate::Fast)
            } else {
                Animation::Steady
            };
        } else {
            actions.unregister(Id::Edit);
        }
        // A held SAVE from another page still owns its release. In
        // particular it may have opened the timing overlay before SEQ.
        if seq.page == Some(SeqPage::Generate) && !actions[Id::Save].is_down() {
            actions.unregister(Id::Save);
        } else {
            actions.register(Id::Save);
        }
        if seq.page == Some(SeqPage::Take) || (saving && nav.view == View::Sequencer) {
            actions.unregister(Id::Rec);
        } else {
            actions.register(Id::Rec);
            actions.rec_mut().set_recording(recording);
        }
        if saving {
            actions.unregister(Id::Play);
        } else if seq.transport.playing() {
            actions.register(Id::Play).pulse_on(Beat::Quarter);
            actions.play_mut().set_color(PlayColor::Green);
        } else {
            actions.register(Id::Play).steady();
            actions.play_mut().set_color(PlayColor::Amber);
        }
    }

    /// Project onto one complete lamp image without touching the piano.
    pub(super) fn render(
        &mut self,
        leds: &mut Leds,
        tick: u32,
        phase: Option<u8>,
        octave: i8,
    ) -> Lamps {
        // The audio clock gives 256 steps per quarter. The only synced
        // pulse repeats every quarter, so its whole-beat count cancels.
        let time = phase.map_or_else(
            || LightTime::from(tick),
            |p| LightTime::synced(tick, u32::from(p) << 8),
        );
        self.lights.apply(&self.actions, leds, time);

        let (down, up) = self.octaves.lights(tick, octave);
        leds.set(Button::OctaveDown, down);
        leds.set(Button::OctaveUp, up);
        let play = self.actions.play();
        Lamps {
            leds: *leds,
            dim_sel: self.actions[Id::Sel].animation() == Some(Animation::Dim),
            steady_play: if play.available() {
                play.color().into()
            } else {
                PlayLedState::Off
            },
        }
    }
}

/// Wrap a batched encoder turn around a nonempty bank of up to 256 entries.
/// A picker may start at -1 so its first clockwise detent selects entry zero.
#[inline]
pub(super) fn turn_index(start: impl Into<i16>, detents: i8, count: usize) -> u8 {
    assert!((1..=256).contains(&count), "invalid panel bank size");
    let count = i16::try_from(count).expect("small panel bank");
    let next = start.into().saturating_add(i16::from(detents));
    u8::try_from(next.rem_euclid(count)).expect("wrapped panel index")
}

/// Whether this picker is visible at the current 100 Hz panel tick.
pub(super) fn preset_feedback_visible(since: u32, now: u32, role: PresetRole) -> bool {
    let lifetime = match role {
        PresetRole::Channel => 75, // 750 ms after the last turn
        PresetRole::Audition(_) | PresetRole::Insert(_) => 100, // one-second choice list
    };
    now.wrapping_sub(since) < lifetime
}

/// Override the pressed pattern key for 100 ms off, then 100 ms on.
pub(super) fn pattern_press_lamp(since: &mut Option<u32>, now: u32) -> Option<bool> {
    const PHASE_TICKS: u32 = 10; // 100 Hz panel clock
    let age = now.wrapping_sub((*since)?);
    if age >= 2 * PHASE_TICKS {
        *since = None;
        return None;
    }
    Some(age >= PHASE_TICKS)
}

/// The active pattern blinks every 2^22 ticks of the 24 MHz crystal
/// (about 175 ms per phase). A recent press overrides only its own key.
pub(super) fn pattern_lamps(
    leds: &mut Leds,
    requested: Slot,
    active: Slot,
    press_lamp: Option<bool>,
    now: u32,
) {
    for (key, slot) in Slot::KEYS {
        let lamp = match (slot == requested, press_lamp) {
            (true, Some(lamp)) => lamp,
            _ => slot != active || (now & (1 << 22)) == 0,
        };
        leds.set(PianoKey::new(key).expect("physical bank key"), lamp);
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Channel {
    #[default]
    One,
    Two,
    Three,
    Four,
}

impl Channel {
    pub(super) const ALL: [Self; CHANNELS] = [Self::One, Self::Two, Self::Three, Self::Four];

    pub(super) const fn index(self) -> usize {
        self as usize
    }

    #[cfg(target_os = "none")]
    pub(super) const fn label(self) -> &'static str {
        ["CH 1", "CH 2", "CH 3", "CH 4"][self.index()]
    }

    #[cfg(target_os = "none")]
    pub(super) const fn short_label(self) -> &'static str {
        ["CH1", "CH2", "CH3", "CH4"][self.index()]
    }

    /// Each channel produces a mono source followed by its instrument-specific auxiliary signal.
    pub(super) const fn source_bus(self) -> usize {
        self.index() << 1
    }

    pub(super) fn turn(&mut self, detents: i8) {
        *self = Self::ALL[usize::from(turn_index(*self as u8, detents, Self::ALL.len()))];
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Assignment {
    pub(super) part: Part,
    pub(super) generation: u32,
}

impl Assignment {
    pub(super) const fn new(part: Part) -> Self {
        Self {
            part,
            generation: 0,
        }
    }
}

/// A musical track in the fixed FM-1 rack. The strip and its mixer input
/// share a physical channel. Replacing the instrument preserves that channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TrackBinding {
    pub(super) strip: Channel,
    pub(super) instrument: InstrumentId<Part>,
    pub(super) generation: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RackBindings {
    /// Compact runtime handles copied to the DSP and held-note tables.
    pub(super) assignments: [Assignment; CHANNELS],
    numbers: [u32; CHANNELS],
    issued: [InstanceCounter; Part::ALL.len()],
}

impl RackBindings {
    /// Packed FM-1 scenes store their four lanes in this track order.
    pub(super) const TRACKS: [TrackId; CHANNELS] = [
        TrackId::new(1).expect("one-based FM-1 track"),
        TrackId::new(2).expect("one-based FM-1 track"),
        TrackId::new(3).expect("one-based FM-1 track"),
        TrackId::new(4).expect("one-based FM-1 track"),
    ];

    const fn new(parts: [Part; CHANNELS]) -> Self {
        let mut rack = Self {
            assignments: [Assignment::new(Part::Bass); CHANNELS],
            numbers: [0; CHANNELS],
            issued: [InstanceCounter::EMPTY; Part::ALL.len()],
        };
        let mut i = 0;
        while i < CHANNELS {
            let part = parts[i];
            rack.assignments[i] = Assignment::new(part);
            rack.numbers[i] = rack.issued[part as usize]
                .allocate(part)
                .expect("four initial instruments")
                .number();
            i = i.saturating_add(1);
        }
        rack
    }

    /// Resolve a project track to its current instrument and physical strip.
    pub(super) fn resolve(&self, track: TrackId) -> Option<TrackBinding> {
        let i = usize::try_from(track.number().checked_sub(1)?).ok()?;
        let strip = *Channel::ALL.get(i)?;
        let assignment = self.assignments[i];
        Some(TrackBinding {
            strip,
            instrument: InstrumentId::new(assignment.part, self.numbers[i])?,
            generation: assignment.generation,
        })
    }

    pub(super) fn tracks(&self) -> [TrackBinding; CHANNELS] {
        Self::TRACKS.map(|track| self.resolve(track).expect("fixed FM-1 track"))
    }

    pub(super) fn replace(&mut self, strip: Channel, part: Part) -> bool {
        let i = strip.index();
        let assignment = &mut self.assignments[i];
        if assignment.part == part {
            return false;
        }
        let Some(id) = self.issued[part as usize].allocate(part) else {
            return false;
        };
        self.numbers[i] = id.number();
        assignment.part = part;
        assignment.generation = assignment.generation.wrapping_add(1);
        true
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum View {
    Scope,
    SampleEdit,
    Clipboard,
    VoiceMode,
    Envelope,
    Arp,
    Lfo,
    Fx,
    Mixer,
    Channel,
    MasterFx(Option<Device>),
    BeatFx(BeatEffect),
    Sequencer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PresetRole {
    Channel,
    Audition(Part),
    Insert(u8),
}

impl View {
    fn editor(part: Part) -> Self {
        if part == Part::Sampler {
            Self::SampleEdit
        } else if part.has_voice_modes() {
            Self::VoiceMode
        } else {
            Self::Scope
        }
    }

    pub(super) fn is_mixer(self) -> bool {
        matches!(self, Self::Mixer | Self::Channel)
    }

    pub(super) fn has_solo_button(self) -> bool {
        self == Self::Scope || self.is_mixer()
    }

    fn is_fx_bank(self) -> bool {
        matches!(self, Self::BeatFx(_) | Self::Fx)
    }

    pub(super) fn shows_trace(self, part: Part) -> bool {
        match self {
            Self::Scope | Self::Fx | Self::BeatFx(_) => true,
            Self::SampleEdit => part == Part::Sampler,
            Self::Clipboard
            | Self::Envelope
            | Self::VoiceMode
            | Self::Lfo
            | Self::Arp
            | Self::Mixer
            | Self::Channel
            | Self::MasterFx(_)
            | Self::Sequencer => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Polyphony {
    pub(super) mode: VoiceMode,
    chord: Chord,
    spread: u8,
}

impl Polyphony {
    pub(super) const INITIAL: Self = Self {
        mode: VoiceMode::Poly,
        chord: Chord::MAJOR,
        spread: 50,
    };

    pub(super) const fn chord(chord: Chord) -> Self {
        Self {
            mode: VoiceMode::Chord(chord),
            chord,
            ..Self::INITIAL
        }
    }

    pub(super) fn label(mode: VoiceMode) -> &'static str {
        match mode {
            VoiceMode::Poly => "POLY",
            VoiceMode::Unison | VoiceMode::Spread(_) => "UNISON",
            VoiceMode::Chord(chord) => chord.name(),
        }
    }

    pub(super) fn edit(&mut self, select: i8, algorithm: i8, sel: bool, knob1: i8) {
        let index: i16 = match self.mode {
            VoiceMode::Poly => 0,
            VoiceMode::Chord(_) => 1,
            VoiceMode::Unison | VoiceMode::Spread(_) => 2,
        };
        let next = index
            .saturating_add(i16::from(select))
            .saturating_add(i16::from(sel))
            .rem_euclid(3);
        self.mode = match next {
            0 => VoiceMode::Poly,
            1 => {
                // Cancel contrary turns before browsing. Any real movement
                // leaves USER or resets the current factory inversion.
                self.chord = self.chord.turn(algorithm.saturating_add(knob1));
                VoiceMode::Chord(self.chord)
            }
            _ => {
                // Combine both encoders before clamping so opposite turns
                // cancel even at the ends of the spread range.
                let spread = i16::from(self.spread)
                    .saturating_add(i16::from(algorithm))
                    .saturating_add(i16::from(knob1));
                self.spread = spread.clamp(0, 100).to_le_bytes()[0];
                if self.spread == 50 {
                    VoiceMode::Unison
                } else {
                    VoiceMode::Spread(self.spread)
                }
            }
        };
    }

    fn play_chord(&mut self, chord: Chord) {
        self.chord = chord;
        self.mode = VoiceMode::Chord(chord);
    }
}

/// The display needs only the selected slot. Keep the bank on the input
/// task so a saved shape can outlive its strip without entering DSP jobs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct MemoryView {
    pub(super) slot: u8,
    pub(super) stored: Option<Chord>,
    pub(super) feedback: MemoryFeedback,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum MemoryFeedback {
    #[default]
    Idle,
    Learned,
    Invalid,
    Recalled,
    Empty,
}

/// Eight session memories shared by the four strips. Recalling a shape
/// copies it into the instrument, so overwriting a slot never retunes it.
pub(super) struct ChordMemory {
    slots: [Option<Chord>; 8],
    slot: u8,
    feedback: MemoryFeedback,
}

impl ChordMemory {
    pub(super) const EMPTY: Self = Self {
        slots: [None; 8],
        slot: 0,
        feedback: MemoryFeedback::Idle,
    };

    pub(super) fn view(&self) -> MemoryView {
        MemoryView {
            slot: self.slot,
            stored: self.slots[usize::from(self.slot)],
            feedback: self.feedback,
        }
    }

    pub(super) fn dismiss(&mut self) {
        self.feedback = MemoryFeedback::Idle;
    }

    pub(super) fn edit(
        &mut self,
        keyboard: &mut Polyphony,
        [_, inversion, select, action]: [i8; 4],
        learn: impl FnOnce() -> Option<Chord>,
    ) {
        // A single sweep can select a destination and store into it. Browse
        // without revoicing, then explicitly recall with a left turn of K4.
        self.slot = turn_index(self.slot, select, self.slots.len());
        let slot = &mut self.slots[usize::from(self.slot)];
        if action < 0 {
            if let Some(chord) = *slot {
                keyboard.play_chord(chord);
                self.feedback = MemoryFeedback::Recalled;
            } else {
                self.feedback = MemoryFeedback::Empty;
            }
        } else if action > 0 {
            // Keep the input chord sounding as played. Switching to Chord
            // here would rebuild it on the newest finger until key-up.
            if let Some(chord) = learn() {
                *slot = Some(chord);
                self.feedback = MemoryFeedback::Learned;
            } else {
                self.feedback = MemoryFeedback::Invalid;
            }
        }
        if inversion != 0
            && let VoiceMode::Chord(chord) = keyboard.mode
        {
            keyboard.play_chord(chord.invert(inversion));
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PageButton {
    Visual,
    Home,
    Edit,
    HoldEdit,
    Arp,
    Lfo,
    Env,
    Fx,
    Glo,
    GlobalFx,
    Seq,
}

/// In JAM, wait for release so SAVE can also modify a scene key.
#[derive(Default)]
pub(super) struct SaveButton {
    jam_held: bool,
    requested: bool,
}

impl SaveButton {
    pub(super) fn update(&mut self, jam: bool, pressed: bool, released: bool) {
        if jam {
            self.jam_held |= pressed;
            if released {
                self.requested |= core::mem::take(&mut self.jam_held);
            }
        } else {
            self.jam_held = false;
            self.requested |= pressed;
        }
    }

    pub(super) fn cancel_hold(&mut self) {
        self.jam_held = false;
    }

    pub(super) fn take_request(&mut self, ready: bool) -> bool {
        ready && core::mem::take(&mut self.requested)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SceneKey {
    Launch(u8),
    Store(u8),
}

impl SceneKey {
    /// Lowest F/G/A/B always launch. Holding SAVE adds C/D/E/F as store keys.
    pub(super) fn from_key(index: u8, save: bool) -> Option<Self> {
        match index {
            0 | 2 | 4 | 6 => Some(Self::Launch(index / 2)),
            7 | 9 | 11 | 12 if save => Some(Self::Store(index.saturating_sub(6) / 2)),
            _ => None,
        }
    }
}

/// A press stays with its original page and channel for the 600 ms hold.
pub(super) struct PagePress<T>(TapHold<T>);

impl<T> Default for PagePress<T> {
    fn default() -> Self {
        Self(TapHold::new(60)) // Panel ticks at 100 Hz.
    }
}

pub(super) type EditButton = PagePress<View>;

impl EditButton {
    /// EDIT owns PRESETS from the first sweep through the release sweep.
    /// Only an unused short press can still open the page's tap editor.
    // Keep the picker and page lamp logic in flash. Their caller runs
    // from SRAM alongside the Hub update buffers and both CPU stacks.
    #[cfg_attr(target_os = "none", inline(never))]
    pub(super) fn assignment(
        &mut self,
        nav: &mut Navigation,
        pressed: bool,
        down: bool,
        tick: u32,
        presets: &mut i8,
    ) -> Option<PageButton> {
        let gesture = self.0.update(Some(nav.view), pressed, down, tick);
        if pressed {
            nav.press(PageButton::HoldEdit);
        }
        nav.instrument_swap?;
        if down {
            // A turn consumes the tap even if the player dials back to the
            // original instrument before the audition delay elapses.
            if *presets != 0 {
                self.0.activate();
            }
            return None;
        }

        // Apply the last turn to the old destination before switching PRESETS
        // back to channel selection. A quick release skips the audition delay.
        let last = core::mem::take(presets);
        nav.turn(0, last);
        nav.finish_swap();
        (last == 0 && gesture == Some(Gesture::Tap)).then_some(PageButton::Edit)
    }

    /// The pattern bank keeps tap-to-edit and hold-to-generate.
    pub(super) fn update(
        &mut self,
        wait_for_hold: bool,
        pressed: bool,
        down: bool,
        tick: u32,
    ) -> Option<PageButton> {
        self.0
            .update(
                wait_for_hold.then_some(View::Sequencer),
                pressed,
                down,
                tick,
            )
            .map(|action| match action {
                Gesture::Tap => PageButton::Edit,
                Gesture::Hold => PageButton::HoldEdit,
            })
    }
}

pub(super) type SelButton = PagePress<(View, Channel)>;

impl SelButton {
    /// A scope tap gates the pattern, leaving the strip open for live keys.
    /// Only HOME + SEL reaches the instrument's waveform source switch.
    pub(super) fn scope(
        &mut self,
        nav: &mut Navigation,
        seq: &mut Sequencer,
        source_chord: bool,
        pressed: bool,
        down: bool,
        tick: u32,
    ) -> bool {
        if source_chord {
            // Consume the whole press, even if HOME is released first.
            self.0.cancel();
            return true;
        }
        if self.select(nav, View::Scope, pressed, down, tick) {
            seq.toggle_track(nav.focus);
        }
        false
    }

    /// Return true when the current page should handle its ordinary SEL action.
    pub(super) fn select(
        &mut self,
        nav: &mut Navigation,
        view: View,
        pressed: bool,
        down: bool,
        tick: u32,
    ) -> bool {
        let soloed = nav.solo == Some(nav.focus);
        let target = (view.has_solo_button() && !soloed).then_some((view, nav.focus));
        match self.0.update(target, pressed, down, tick) {
            Some(Gesture::Hold) => nav.solo = Some(nav.focus),
            Some(Gesture::Tap) if view.has_solo_button() && soloed => nav.solo = None,
            Some(Gesture::Tap) => return true,
            None => (),
        }
        false
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PickerFeedback {
    pub(super) since: u32,
    insert: Option<u8>,
}

/// The topmost control layer owns both a key and its lamp. GLO covers
/// the visualizer without changing the page or its saved edit state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Layer {
    Page,
    Visual,
    VisualEdit,
    QuickMix,
}

impl Layer {
    pub(super) fn patterns(self) -> bool {
        matches!(self, Self::Visual | Self::VisualEdit)
    }

    /// The sampler pad lights and the note dispatcher use the same map.
    /// Key releases always go to the owner of the original press.
    pub(super) fn plays(self, key: PianoKey) -> bool {
        match self {
            Self::Page => true,
            Self::QuickMix => !crate::quick_mix::MUTE_KEYS.contains(&key.index()),
            Self::Visual | Self::VisualEdit => !crate::keys::STEP_KEYS.contains(&key.index()),
        }
    }

    pub(super) fn mute_lamps(self, leds: &mut Leds, mixer: &crate::mixer::Mixer) {
        if self == Self::QuickMix {
            for (i, index) in crate::quick_mix::MUTE_KEYS.into_iter().enumerate() {
                let key = PianoKey::new(index).expect("physical mute key");
                leds.set(key, mixer.0[i].enabled);
            }
        }
    }
}

/// Deltas still available to the active page after the overlay consumes its own.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Turns {
    pub(super) knobs: [i8; 4],
    pub(super) algorithm: i8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Navigation {
    visual: Option<Scene>,
    pub(super) tuning: Tuning,
    pub(super) clip_request: crate::clipboard::Request,
    pub(super) view: View,
    pub(super) focus: Channel,
    pub(super) solo: Option<Channel>,
    pub(super) picker_feedback: Option<PickerFeedback>,
    /// Instrument shown in the swap header. The current assignment keeps playing until it settles.
    pub(super) instrument_swap: Option<Part>,
    bass_slot: Option<u8>,
    master_parent: View,
    bank_parent: View,
    beat_effect: BeatEffect,
    pub(super) beat_steps: [wavegraph_fx::StepPattern; CHANNELS],
    pub(super) slicer_steps: [wavegraph_fx::StepPattern; CHANNELS],
    pub(super) filter_picks: [FilterPick; CHANNELS],
    insert_slot: Option<u8>,
    pub(super) insert_kinds: [[InsertKind; INSERT_SLOTS]; CHANNELS],
    pub(super) bass_presets: [PresetSelection; CHANNELS],
    pub(super) rack: RackBindings,
}

impl Navigation {
    /// Resolve the current page on the press edge. A held OCT key cannot
    /// fire again when the visible layer, channel, or pattern changes.
    #[cfg_attr(target_os = "none", inline(never))]
    pub(super) fn octave_keys<const N: usize>(
        &mut self,
        scan: &fm1_controls::Scan,
        seq: &mut Sequencer,
        piano: &mut Piano<N>,
        quick_mix: bool,
        house: bool,
    ) {
        let down = scan.pressed(Button::OctaveDown);
        let up = scan.pressed(Button::OctaveUp);
        if !down && !up {
            return;
        }
        let binding = Octaves::bind(self, seq, quick_mix, house);
        if scan.is_down(Button::OctaveDown) && scan.is_down(Button::OctaveUp) {
            if binding == Octaves::Pitch {
                piano.octave = 0;
            }
            return;
        }
        let delta = if down { -1 } else { 1 };
        match binding {
            Octaves::Pitch => piano.shift_octave(delta),
            Octaves::Pages { previous, next } if (down && previous) || (up && next) => {
                if self.view.is_fx_bank() {
                    self.view = self.other_fx_bank();
                } else {
                    seq.turn_bar(self.part(), house, delta);
                }
            }
            Octaves::Pages { .. } => {}
        }
    }

    pub(super) const INITIAL: Self = Self {
        visual: None,
        tuning: Tuning::INITIAL,
        clip_request: crate::clipboard::Request::INITIAL,
        view: View::Scope,
        focus: Channel::One,
        solo: None,
        picker_feedback: None,
        instrument_swap: None,
        bass_slot: None,
        master_parent: View::Mixer,
        bank_parent: View::Scope,
        beat_effect: BeatEffect::Echo,
        beat_steps: [wavegraph_fx::StepPattern::ALL; CHANNELS],
        slicer_steps: [wavegraph_fx::StepPattern::FIRST_HALF; CHANNELS],
        filter_picks: [FilterPick::INITIAL; CHANNELS],
        insert_slot: None,
        insert_kinds: [
            InsertKind::factory(Part::Bass),
            InsertKind::factory(Part::Bass),
            InsertKind::factory(Part::Tr808),
            InsertKind::factory(Part::Tr909),
        ],
        bass_presets: [
            PresetSelection::FIRST,
            PresetSelection::SECOND,
            PresetSelection::FIRST,
            PresetSelection::FIRST,
        ],
        rack: RackBindings::new([Part::Bass, Part::Bass, Part::Tr808, Part::Tr909]),
    };

    #[cfg(test)]
    pub(super) const SYNTH_RACK: Self = Self {
        bass_presets: [PresetSelection::FIRST; CHANNELS],
        insert_kinds: [
            InsertKind::factory(Part::Mono),
            InsertKind::factory(Part::Wavetable),
            InsertKind::factory(Part::Bass),
            InsertKind::factory(Part::Tr909),
        ],
        rack: RackBindings::new([Part::Mono, Part::Wavetable, Part::Bass, Part::Tr909]),
        ..Self::INITIAL
    };

    pub(super) fn beat_pattern_mut(&mut self) -> Option<&mut wavegraph_fx::StepPattern> {
        let i = self.focus.index();
        match self.view {
            View::BeatFx(BeatEffect::Echo) => Some(&mut self.beat_steps[i]),
            View::BeatFx(BeatEffect::Slicer) => Some(&mut self.slicer_steps[i]),
            _ => None,
        }
    }

    fn finish_swap(&mut self) {
        if let Some(selected) = self.instrument_swap.take() {
            self.assign(selected);
            self.picker_feedback = None;
            self.bass_slot = None;
        }
    }

    /// Both the bank and the visualizer launch the focused strip's clip.
    /// The sequencer can still point to the last channel edited in SEQ.
    pub(super) fn choose_pattern(&self, seq: &mut Sequencer, scan: &fm1_controls::Scan) -> bool {
        let mut changed = false;
        for (key, slot) in Slot::KEYS {
            if scan.pressed(PianoKey::new(key).expect("physical bank key")) {
                seq.channel = self.focus;
                seq.choose(self.part(), slot);
                changed = true;
            }
        }
        changed
    }

    pub(super) fn layer(&self, quick_mix: bool) -> Layer {
        if quick_mix {
            Layer::QuickMix
        } else if self.visual().is_none() {
            Layer::Page
        } else if self.tuning.editing {
            Layer::VisualEdit
        } else {
            Layer::Visual
        }
    }

    /// Route ALGORITHM once, before either the preset picker or the voice
    /// sees its delta. PRESETS and SELECT stay with the instrument.
    pub(super) fn route_turns(&mut self, quick_mix: bool, knobs: [i8; 4], algorithm: i8) -> Turns {
        match self.layer(quick_mix) {
            Layer::VisualEdit => {
                self.tuning.turn(knobs);
                self.tuning.mode = self.tuning.mode.turn(algorithm);
                Turns::default()
            }
            Layer::QuickMix => Turns {
                knobs,
                algorithm: 0,
            },
            Layer::Page | Layer::Visual => {
                self.turn_algorithm(algorithm);
                Turns { knobs, algorithm }
            }
        }
    }

    /// Momentary GLO borrows the display with a mixer copy of Navigation.
    pub(super) fn visual(&self) -> Option<Scene> {
        if self.view == View::Scope {
            self.visual
        } else {
            None
        }
    }

    // Page transitions run only on button edges. Keep them out of the SRAM hot path.
    #[cfg_attr(target_os = "none", inline(never))]
    pub(super) fn press(&mut self, button: PageButton) {
        if button == PageButton::Visual {
            self.picker_feedback = None;
            self.visual = Some(Scene::next(self.visual));
            return;
        }
        if self.visual.is_some() && button == PageButton::Edit {
            self.tuning.editing ^= true;
            return;
        }
        self.tuning.editing = false;
        if self.visual.take().is_some() && matches!(button, PageButton::Home | PageButton::Fx) {
            // Both exits dismiss the channel badge. Preserve the selected
            // control beneath the full-screen scene.
            self.picker_feedback = None;
            return;
        }
        if self.instrument_swap.is_some() {
            // Leaving the picker takes the displayed choice immediately.
            self.finish_swap();
            if matches!(button, PageButton::Edit | PageButton::Home) {
                return;
            }
        }
        let next = match button {
            PageButton::Home => self.back(),
            PageButton::HoldEdit => {
                if self.can_swap() {
                    self.instrument_swap = Some(self.part());
                    self.picker_feedback = None;
                    self.bass_slot = None;
                }
                return;
            }
            PageButton::Fx if self.view.is_fx_bank() => self.close_fx_bank(),
            PageButton::Edit if self.view.is_fx_bank() => self.other_fx_bank(),
            PageButton::Edit if matches!(self.view, View::MasterFx(_)) => {
                self.bank_parent = self.view;
                View::BeatFx(self.beat_effect)
            }
            PageButton::Fx if matches!(self.view, View::MasterFx(_)) => {
                if self.master_parent == View::Channel {
                    View::Channel
                } else {
                    View::Mixer
                }
            }
            PageButton::Glo if matches!(self.view, View::MasterFx(_)) => {
                self.bank_parent = View::Scope;
                if self.master_parent == View::Fx {
                    View::Fx
                } else {
                    View::BeatFx(self.beat_effect)
                }
            }
            PageButton::GlobalFx => self.open_master(),
            PageButton::Fx if self.view.is_mixer() => self.open_master(),
            PageButton::Glo if self.view.is_fx_bank() => self.open_master(),
            PageButton::Edit if self.view.is_mixer() => View::Clipboard,
            PageButton::Edit if self.view == View::Clipboard => View::Mixer,
            PageButton::Glo if self.view.is_mixer() => View::Scope,
            PageButton::Glo => View::Mixer,
            PageButton::Edit if self.view == View::Scope => View::editor(self.part()),
            PageButton::Edit if !matches!(self.view, View::VoiceMode | View::SampleEdit) => {
                self.view
            }
            PageButton::Lfo if self.view != View::Lfo => View::Lfo,
            PageButton::Arp if self.view != View::Arp => View::Arp,
            PageButton::Fx => {
                self.bank_parent = View::Scope;
                View::BeatFx(self.beat_effect)
            }
            PageButton::Seq if self.view != View::Sequencer => View::Sequencer,
            PageButton::Env if self.view != View::Envelope => View::Envelope,
            _ => View::Scope,
        };
        if self.view != next {
            self.bass_slot = None;
        }
        self.view = next;
    }

    /// OCT and EDIT change panes without resetting either selection.
    fn other_fx_bank(&mut self) -> View {
        self.picker_feedback = None;
        if self.view == View::Fx {
            View::BeatFx(self.beat_effect)
        } else {
            View::Fx
        }
    }

    /// FX leaves either pane in one tap, including from an insert editor.
    fn close_fx_bank(&mut self) -> View {
        self.picker_feedback = None;
        core::mem::replace(&mut self.bank_parent, View::Scope)
    }

    /// HOME clears a visible selection before leaving its page.
    fn back(&mut self) -> View {
        self.picker_feedback = None;
        match self.view {
            View::Scope | View::Envelope if self.bass_slot.take().is_some() => self.view,
            View::Fx if self.insert_slot.take().is_some() => View::Fx,
            View::Fx | View::BeatFx(_) => self.close_fx_bank(),
            View::MasterFx(Some(_)) => View::MasterFx(None),
            View::MasterFx(None) => match self.master_parent {
                View::BeatFx(_) => View::BeatFx(self.beat_effect),
                origin => origin,
            },
            View::Channel => View::Mixer,
            View::Scope
            | View::SampleEdit
            | View::Clipboard
            | View::VoiceMode
            | View::Envelope
            | View::Arp
            | View::Lfo
            | View::Mixer
            | View::Sequencer => View::Scope,
        }
    }

    fn open_master(&mut self) -> View {
        if !matches!(self.view, View::MasterFx(_)) {
            self.master_parent = self.view;
            self.bank_parent = View::Scope;
        }
        View::MasterFx(None)
    }

    pub(super) fn part(&self) -> Part {
        self.rack.assignments[self.focus.index()].part
    }

    pub(super) fn can_swap(&self) -> bool {
        self.visual.is_none()
            && matches!(self.view, View::Scope | View::Mixer | View::Channel)
            && self.instrument_swap.is_none()
    }

    pub(super) fn at_instrument_home(&self) -> bool {
        self.view == View::Scope
            && self.visual.is_none()
            && self.bass_slot.is_none()
            && self.instrument_swap.is_none()
            && self.picker_feedback.is_none()
    }

    pub(super) fn preset_role(&self) -> PresetRole {
        if let Some(selected) = self.instrument_swap {
            PresetRole::Audition(selected)
        } else if let Some(slot) = self.picker_feedback.and_then(|feedback| feedback.insert) {
            PresetRole::Insert(slot)
        } else {
            PresetRole::Channel
        }
    }

    fn assign(&mut self, part: Part) {
        if self.rack.replace(self.focus, part) {
            self.bass_slot = None;
        }
    }

    /// Time picker feedback and instrument audition from the retained panel scan.
    pub(super) fn poll_pickers(&mut self, tick: u32, presets_turned: bool, algorithm_turned: bool) {
        const SETTLE_TICKS: u32 = 20; // 200 ms at 100 Hz
        let insert = self.insert_slot().filter(|_| algorithm_turned);
        if presets_turned || insert.is_some() {
            self.picker_feedback = Some(PickerFeedback {
                since: tick,
                insert,
            });
        }
        let Some(PickerFeedback { since, .. }) = self.picker_feedback else {
            return;
        };
        if let Some(selected) = self.instrument_swap
            && selected != self.part()
            && tick.wrapping_sub(since) >= SETTLE_TICKS
        {
            self.assign(selected);
        }
        // Auditioning the sound and dismissing the picker have independent deadlines.
        if !preset_feedback_visible(since, tick, self.preset_role()) {
            self.picker_feedback = None;
        }
    }

    pub(super) fn insert_slot(self) -> Option<u8> {
        self.insert_slot.filter(|_| self.view == View::Fx)
    }

    #[cfg(test)]
    pub(super) fn bass_knob(self) -> Option<Knob> {
        match self.bass_control()? {
            Control::Knob(knob) => Some(knob),
            Control::Waveform | Control::Muffler => None,
        }
    }

    pub(super) fn bass_control(self) -> Option<Control> {
        self.bass_slot.and_then(Control::at)
    }

    /// Preset requests and their insert types travel in the same retained snapshot.
    pub(super) fn turn_algorithm(&mut self, detents: i8) {
        if detents == 0 {
            return;
        }
        if let Some(slot) = self.insert_slot() {
            let kind = &mut self.insert_kinds[self.focus.index()][usize::from(slot)];
            *kind = kind.turn(detents);
            return;
        }
        if self.part() != Part::Bass
            || !matches!(self.view, View::Scope | View::Envelope)
            || self.bass_control().is_some()
        {
            return;
        }
        let i = self.focus.index();
        self.bass_presets[i].turn(detents);
        let sound = PRESETS[usize::from(self.bass_presets[i].index)];
        self.insert_kinds[i] = sound.inserts.map(|insert| insert.kind());
        self.beat_steps[i] = sound.echo_steps;
        self.slicer_steps[i] = sound.slicer_steps;
    }

    #[cfg_attr(target_os = "none", inline(never))]
    pub(super) fn turn(&mut self, select: i8, presets: i8) {
        if select != 0
            && matches!(self.view, View::Scope | View::Envelope)
            && self.part() == Part::Bass
        {
            // Enter at Overdrive clockwise or the waveform switch counterclockwise.
            let start = self.bass_slot.unwrap_or(if select > 0 {
                Knob::LOWER_ROW_START - 1
            } else {
                0
            });
            self.bass_slot = Some(turn_index(start, select, Control::COUNT));
        }
        if let View::BeatFx(effect) = self.view {
            self.beat_effect = effect.turn(select);
            self.view = View::BeatFx(self.beat_effect);
        }
        if self.view == View::Fx && select != 0 {
            let start = self
                .insert_slot
                .map_or(if select > 0 { -1 } else { 0 }, i16::from);
            self.insert_slot = Some(turn_index(start, select, INSERT_SLOTS));
        }
        if let View::MasterFx(row) = self.view {
            self.view = View::MasterFx(Device::select(row, select));
        }
        if select != 0 && self.view.is_mixer() && self.instrument_swap.is_none() {
            let detents = if self.view == View::Mixer && select > 0 {
                select.saturating_sub(1)
            } else {
                select
            };
            self.focus.turn(detents);
            self.view = View::Channel;
        }
        if presets == 0 {
            return;
        }
        if let Some(selected) = &mut self.instrument_swap {
            selected.turn(presets);
        } else {
            let previous = self.focus;
            self.focus.turn(presets);
            if self.focus != previous {
                self.bass_slot = None;
                if matches!(self.view, View::SampleEdit | View::VoiceMode) {
                    self.view = View::editor(self.part());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fx_hold_cycles_once_without_opening_beat_fx_or_losing_the_dial() {
        use fm1_controls::Scan;
        let note = PianoKey::WHITE[4].into();
        let idle = [note];
        let down = [note, Button::Fx.into()];
        let mut nav = Navigation::INITIAL;
        nav.turn(1, 0);
        let selected = nav;
        let mut buttons = page_buttons(&nav);
        for scene in [Scene::Vortex, Scene::Ribbon, Scene::Orbit, Scene::Vortex] {
            buttons.actions.update(&Scan::from_switches(&idle, &down));
            assert_eq!(buttons.page_press(&nav, u32::MAX - 9), None);
            buttons.actions.update(&Scan::from_switches(&down, &down));
            assert_eq!(buttons.page_press(&nav, 49), None);
            nav.press(buttons.page_press(&nav, 50).expect("600 ms hold"));
            assert_eq!(nav.visual(), Some(scene));
            buttons.bind(
                &nav,
                &Sequencer::INITIAL,
                false,
                None,
                Recording::Idle,
                false,
            );
            let mut leds = Leds::default();
            buttons.render(&mut leds, 125, None, 0);
            assert!(!leds.is_on(Button::Fx));
            assert!(leds.is_on(Button::Lfo));
            assert_eq!(buttons.page_press(&nav, 120), None);
            buttons.actions.update(&Scan::from_switches(&down, &idle));
            assert_eq!(buttons.page_press(&nav, 121), None);
        }
        let home = [note, Button::Home.into()];
        let mut gesture = TapHold::new(60);
        for (from, to, tick) in [
            (&idle[..], &home[..], 130),
            (&home, &home, 190),
            (&home, &idle, 191),
            (&idle, &home, 200),
            (&home, &idle, 201),
        ] {
            let scan = Scan::from_switches(from, to);
            buttons.actions.update(&scan);
            if buttons.home_tap(&mut gesture, &scan, tick) {
                assert_eq!(tick, 201);
                nav.press(PageButton::Home);
            }
            assert_eq!(gesture.is_held(), tick == 190);
        }
        assert_eq!(nav, selected);
        buttons
            .actions
            .update(&Scan::from_switches(&idle, &[note, Button::Lfo.into()]));
        assert_eq!(buttons.page_press(&nav, 202), Some(PageButton::Lfo));
    }

    #[test]
    fn glo_fx_cancels_the_scope_tap_in_both_orders() {
        use fm1_controls::Scan;
        let fx = Button::Fx.into();
        let glo = Button::Glo.into();
        let both = [fx, glo];
        for first in [&[][..], &[fx], &[glo]] {
            for last in [&[][..], &[fx], &[glo]] {
                let nav = Navigation::INITIAL;
                let mut buttons = page_buttons(&nav);
                let mut prev = &[][..];
                for (tick, keys) in [(0, first), (10, &both[..]), (70, last), (80, &[])] {
                    buttons.actions.update(&Scan::from_switches(prev, keys));
                    assert_eq!(buttons.page_press(&nav, tick), None);
                    assert_eq!(buttons.actions.chord_pressed(Id::Glo, Id::Fx), tick == 10);
                    prev = keys;
                }
            }
        }
    }

    #[test]
    fn visual_edit_takes_the_four_knobs_on_press_and_leaves_presets_free() {
        let mut nav = Navigation::INITIAL;
        let mut edit = EditButton::default();
        let turns = [3, -1, 4, 7];
        nav.press(PageButton::Visual);
        assert!(!nav.can_swap());
        assert_eq!(nav.route_turns(false, turns, 0).knobs, turns);
        nav.press(edit.update(false, true, true, 0).expect("EDIT down"));
        assert_eq!(edit.update(false, false, true, 61), None);
        nav.turn(0, 1);
        assert_eq!(nav.focus, Channel::Two);
        assert_eq!(nav.instrument_swap, None);
        assert_eq!(edit.update(false, false, false, 62), None);
        assert_eq!(
            page_buttons(&nav).actions[Id::Edit].animation(),
            Some(Animation::Blink(Rate::Fast))
        );
        assert_eq!(nav.route_turns(true, turns, 0).knobs, turns);
        assert_eq!(nav.tuning.amounts, [0; 4]);
        assert_eq!(nav.route_turns(false, turns, 0).knobs, [0; 4]);
        assert_eq!(nav.tuning.amounts, turns);
        nav.press(PageButton::Visual);
        assert!(nav.tuning.editing);
        nav.press(PageButton::Edit);
        assert_eq!(nav.route_turns(false, turns, 0).knobs, turns);
        assert_eq!(
            page_buttons(&nav).actions[Id::Edit].animation(),
            Some(Animation::Steady)
        );
        nav.press(PageButton::Edit);
        nav.press(PageButton::Home);
        assert!(nav.can_swap());
        assert_eq!(nav.route_turns(false, turns, 0).knobs, turns);
        assert_eq!(nav.tuning.amounts, turns);
    }

    #[test]
    fn visual_white_keys_switch_only_the_focused_channel() {
        use fm1_controls::Scan;
        let mut nav = Navigation::INITIAL;
        let mut seq = Sequencer::INITIAL;
        nav.press(PageButton::Visual);
        nav.turn(0, 1);
        assert_eq!(nav.focus, Channel::Two);
        for (index, slot) in Slot::KEYS {
            let down = [PianoKey::new(index).expect("white key").into()];
            let scan = Scan::from_switches(&[], &down);
            assert!(nav.choose_pattern(&mut seq, &scan));
            assert_eq!(seq.slot(Channel::Two, Part::Bass), slot);
            assert_eq!(seq.slot(Channel::One, Part::Bass), Slot::FIRST);
            assert_eq!(seq.page, None);
            assert!(!nav.choose_pattern(&mut seq, &Scan::from_switches(&down, &down)));
        }
        for key in PianoKey::BLACK {
            let scan = Scan::from_switches(&[], &[key.into()]);
            assert!(!nav.choose_pattern(&mut seq, &scan));
        }
        assert_eq!(nav.visual(), Some(Scene::Vortex));
    }

    #[test]
    fn visual_algorithm_owns_the_whole_turn_before_preset_and_voice_dispatch() {
        use crate::visualizer::Mode;
        for select in [0, 1] {
            let mut nav = Navigation::INITIAL;
            nav.turn(select, 0);
            nav.press(PageButton::Visual);
            nav.press(PageButton::Edit);
            let start = nav;
            for (delta, mode) in [
                (-1, Mode::Terrain),
                (2, Mode::Plasma),
                (1, Mode::Tunnel),
                (i8::MIN, Mode::Tunnel),
                (i8::MAX, Mode::Plasma),
                (-1, Mode::Feedback),
            ] {
                assert_eq!(nav.route_turns(false, [0; 4], delta), Turns::default());
                assert_eq!(nav.tuning.mode, mode);
            }
            assert_eq!(nav, start);
            nav.press(PageButton::Edit);
            assert_eq!(nav.route_turns(false, [0; 4], 1).algorithm, 1);
            assert_eq!(nav.tuning.mode, Mode::Feedback);
            assert_eq!(nav.bass_presets == start.bass_presets, select != 0);
        }
    }

    #[test]
    fn short_fx_exits_like_home_and_requires_another_tap_for_beat_fx() {
        use fm1_controls::Scan;
        for editing in [false, true] {
            let mut nav = Navigation::INITIAL;
            nav.turn(1, 0);
            let selected = nav;
            nav.press(PageButton::Visual);
            if editing {
                nav.press(PageButton::Edit);
            }
            let mut buttons = page_buttons(&nav);
            let down = [Button::Fx.into()];
            for tick in [0, 70] {
                buttons.actions.update(&Scan::from_switches(&[], &down));
                assert_eq!(buttons.page_press(&nav, tick), None);
                buttons.actions.update(&Scan::from_switches(&down, &[]));
                nav.press(buttons.page_press(&nav, tick + 59).expect("short tap"));
                buttons.bind(
                    &nav,
                    &Sequencer::INITIAL,
                    false,
                    None,
                    Recording::Idle,
                    false,
                );
                if tick == 0 {
                    assert_eq!(nav, selected);
                    assert_eq!(buttons.actions[Id::Fx].animation(), Some(Animation::Steady));
                    assert_eq!(
                        buttons.actions[Id::Edit].animation(),
                        Some(Animation::Steady)
                    );
                    assert_eq!(buttons.page_press(&nav, tick + 60), None);
                }
            }
            assert!(matches!(nav.view, View::BeatFx(_)));
        }
    }

    #[test]
    fn both_visual_exits_dismiss_the_channel_badge() {
        for exit in [PageButton::Fx, PageButton::Home] {
            let mut nav = Navigation::INITIAL;
            nav.press(PageButton::Visual);
            nav.turn(0, 1);
            nav.poll_pickers(10, true, false);
            assert!(nav.picker_feedback.is_some());
            nav.press(exit);
            assert_eq!(nav.focus, Channel::Two);
            assert!(nav.at_instrument_home());
        }
    }

    #[test]
    fn holding_glo_over_a_visual_restores_the_playable_keyboard_and_faders() {
        use crate::{mixer::Mixer, quick_mix};
        for editing in [false, true] {
            let mut nav = Navigation::INITIAL;
            nav.press(PageButton::Visual);
            if editing {
                nav.press(PageButton::Edit);
            }
            let held = nav;
            let mut buttons = page_buttons(&nav);
            let mut glo = quick_mix::button();
            let mut mixer = Mixer::INITIAL;
            mixer.0[1].enabled = false;
            for (tick, down) in [(0, true), (35, true), (40, false)] {
                assert!(!quick_mix::tap(&mut glo, tick == 0, down, false, tick));
                let mixing = glo.is_held();
                let layer = nav.layer(mixing);
                assert_eq!(mixing, tick == 35);
                assert_eq!(layer.patterns(), !mixing);
                assert_eq!(
                    quick_mix::display(nav, mixing).visual().is_some(),
                    layer.patterns()
                );
                buttons.bind(
                    &nav,
                    &Sequencer::INITIAL,
                    mixing,
                    None,
                    Recording::Idle,
                    false,
                );
                assert_eq!(
                    buttons.actions[Id::Fx].animation(),
                    Some(if mixing {
                        Animation::Steady
                    } else {
                        Animation::Blink(Rate::Slow)
                    })
                );
                assert_eq!(
                    buttons.actions[Id::Edit].animation(),
                    Some(if editing && !mixing {
                        Animation::Blink(Rate::Fast)
                    } else {
                        Animation::Steady
                    })
                );
                let mut leds = Leds::default();
                if layer.patterns() {
                    pattern_lamps(&mut leds, Slot::FIRST, Slot::FIRST, None, 0);
                }
                layer.mute_lamps(&mut leds, &mixer);
                for (i, key) in PianoKey::WHITE.into_iter().enumerate() {
                    assert_eq!(layer.plays(key), mixing && i >= CHANNELS);
                    assert_eq!(leds.is_on(key), !mixing || (i < CHANNELS && i != 1));
                }
                assert!(PianoKey::BLACK.into_iter().all(|key| layer.plays(key)));
                if mixing {
                    let knobs = [1, 2, 3, 4];
                    assert_eq!(
                        nav.route_turns(mixing, knobs, -1),
                        Turns {
                            knobs,
                            algorithm: 0
                        }
                    );
                }
                assert_eq!(nav, held);
            }
        }
    }

    #[test]
    fn visual_does_not_intercept_other_page_buttons() {
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::Visual);
        assert!(!nav.at_instrument_home());
        assert_eq!(crate::quick_mix::display(nav, true).visual(), None);
        assert_eq!(nav.visual(), Some(Scene::Vortex));
        nav.press(PageButton::Env);
        assert_eq!(nav.view, View::Envelope);
        nav.press(PageButton::Home);
        assert!(nav.at_instrument_home());
    }

    #[test]
    fn encoder_batches_wrap_before_narrowing_to_a_panel_index() {
        assert_eq!(turn_index(-1_i8, 1, 5), 0);
        assert_eq!(turn_index(0_u8, i8::MIN, 5), 2);
        assert_eq!(turn_index(u8::MAX, i8::MAX, 5), 2);
        assert_eq!(turn_index(0_u8, i8::MIN, 1), 0);
        assert_eq!(turn_index(u8::MAX, 1, 256), 0);
        assert_eq!(turn_index(0_u8, -1, 256), u8::MAX);
    }

    #[test]
    #[should_panic(expected = "invalid panel bank size")]
    fn encoder_rejects_empty_banks() {
        let _ = turn_index(0_u8, 1, 0);
    }

    #[test]
    fn home_shortcut_waits_until_the_instrument_editors_and_pickers_are_closed() {
        let mut nav = Navigation::INITIAL;
        assert!(nav.at_instrument_home());
        nav.turn(1, 0);
        assert!(!nav.at_instrument_home());
        nav.press(PageButton::Home);
        assert!(nav.at_instrument_home());
        nav.press(PageButton::HoldEdit);
        assert!(!nav.at_instrument_home());
        nav.press(PageButton::Home);
        nav.poll_pickers(5, true, false);
        assert!(!nav.at_instrument_home());
        nav.poll_pickers(200, false, false);
        assert!(nav.at_instrument_home());
        nav.press(PageButton::Glo);
        assert!(!nav.at_instrument_home());
    }

    fn page_buttons(nav: &Navigation) -> Buttons {
        let mut buttons = Buttons::new();
        buttons.bind(
            nav,
            &Sequencer::INITIAL,
            false,
            None,
            Recording::Idle,
            false,
        );
        buttons
    }

    #[test]
    fn sel_uses_brightness_for_the_pattern_and_the_edit_blink_for_solo() {
        let mut nav = Navigation::INITIAL;
        let seq = Sequencer::INITIAL;
        let mut buttons = Buttons::new();
        let mut leds = Leds::default();
        let mut dim = DimPwm::default();
        let mut image = buttons.render(&mut leds, 0, None, 0);

        // Neither the default enabled pattern nor a modifier-only action
        // should blink at any point in the full slow blink cycle.
        for setting in [Some(true), None] {
            buttons.bind(&nav, &seq, false, setting, Recording::Idle, false);
            for tick in 0..128 {
                image.advance(Some(buttons.render(&mut leds, tick, None, 0)), &mut dim);
                assert!(image.leds.is_on(Button::Sel));
            }
        }

        // Solo takes precedence over a disabled pattern on the same strip.
        nav.solo = Some(nav.focus);
        nav.instrument_swap = Some(nav.part());
        buttons.bind(&nav, &seq, false, Some(false), Recording::Idle, false);
        for tick in 0..128 {
            image.advance(Some(buttons.render(&mut leds, tick, None, 0)), &mut dim);
            assert_eq!(image.leds.is_on(Button::Sel), tick % 64 < 32);
            assert_eq!(image.leds.is_on(Button::Edit), tick % 64 < 32);
        }
        nav.focus = Channel::Two;
        buttons.bind(&nav, &seq, false, Some(true), Recording::Idle, false);
        assert_eq!(
            buttons.actions[Id::Sel].animation(),
            Some(Animation::Steady)
        );
        nav.focus = Channel::One;
        nav.solo = None;
        buttons.bind(&nav, &seq, false, Some(false), Recording::Idle, false);
        assert_eq!(buttons.actions[Id::Sel].animation(), Some(Animation::Dim));
    }

    #[test]
    fn dim_sel_keeps_its_duty_when_the_scanner_repeats_an_image() {
        use fm1_controls::Scan;
        let nav = Navigation::INITIAL;
        let mut buttons = Buttons::new();
        buttons.bind(
            &nav,
            &Sequencer::INITIAL,
            false,
            Some(false),
            Recording::Idle,
            false,
        );
        let mut leds = Leds::default();
        let mut image = buttons.render(&mut leds, 0, None, 0);
        let mut dim = DimPwm::default();

        // Compare the scanner with an uninterrupted BSP clock. The producer
        // skips both lit and dark slots. A press during a dark slot must
        // still reach the gesture code.
        let mut reference = DimPwm::default();
        for sweep in 0..28 {
            let next = matches!(sweep, 0 | 1 | 7 | 9 | 17 | 23)
                .then(|| buttons.render(&mut leds, 0, None, 0));
            image.advance(next, &mut dim);
            assert_eq!(image.leds.is_on(Button::Sel), reference.sample());
            if sweep == 1 {
                assert!(!image.leds.is_on(Button::Sel));
                buttons
                    .actions
                    .update(&Scan::from_switches(&[], &[Button::Sel.into()]));
                assert!(buttons.actions[Id::Sel].pressed());
            }
        }
    }

    #[test]
    fn octave_arrows_follow_fx_tabs_and_never_change_pitch() {
        use fm1_controls::Scan;
        let mut nav = Navigation::INITIAL;
        let mut seq = Sequencer::INITIAL;
        let mut piano = Piano::<1>::new();
        piano.octave = -2;
        nav.press(PageButton::Fx);
        nav.turn(1, 0);
        let beat = nav.view;
        let mut buttons = page_buttons(&nav);
        let mut leds = Leds::default();
        for (button, expected) in [
            (Button::OctaveUp, beat),
            (Button::OctaveDown, View::Fx),
            (Button::OctaveDown, View::Fx),
            (Button::OctaveUp, beat),
        ] {
            let hit = [button.into()];
            for scan in [
                Scan::from_switches(&[], &hit),
                Scan::from_switches(&hit, &hit),
            ] {
                nav.octave_keys(&scan, &mut seq, &mut piano, false, false);
                assert_eq!(nav.view, expected);
                assert_eq!(piano.octave, -2);
                buttons.bind(&nav, &seq, false, None, Recording::Idle, false);
                for tick in [0, 32] {
                    buttons.render(&mut leds, tick, None, piano.octave);
                    assert_eq!(leds.is_on(Button::OctaveDown), expected == beat);
                    assert_eq!(leds.is_on(Button::OctaveUp), expected == View::Fx);
                }
            }
            if nav.view == View::Fx {
                nav.turn(1, 0);
            }
        }
        nav.press(PageButton::Home);
        assert!(nav.at_instrument_home());
    }

    #[test]
    fn octave_keys_follow_the_edit_bar_and_stop_at_both_ends() {
        use fm1_controls::Scan;
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::Seq);
        let mut seq = Sequencer::INITIAL;
        seq.toggle_page();
        let mut piano = Piano::<1>::new();
        piano.octave = 2;
        let mut buttons = Buttons::new();
        let mut check = |seq: &mut Sequencer, button: Button, bar, down, up| {
            let hit = [button.into()];
            for scan in [
                Scan::from_switches(&[], &hit),
                Scan::from_switches(&hit, &hit),
            ] {
                nav.octave_keys(&scan, seq, &mut piano, false, false);
                assert_eq!(seq.bar, bar);
                assert_eq!(piano.octave, 2);
                buttons.bind(&nav, seq, false, None, Recording::Idle, false);
                let mut leds = Leds::default();
                buttons.render(&mut leds, 32, None, piano.octave);
                assert_eq!(leds.is_on(Button::OctaveDown), down);
                assert_eq!(leds.is_on(Button::OctaveUp), up);
            }
        };
        check(&mut seq, Button::OctaveDown, 0, false, true);
        check(&mut seq, Button::OctaveUp, 1, true, true);
        seq.transport.toggle();
        check(&mut seq, Button::OctaveUp, 1, false, false);
        seq.step_edit();
        check(&mut seq, Button::OctaveUp, 2, true, true);
        check(&mut seq, Button::OctaveUp, 3, true, false);
        check(&mut seq, Button::OctaveUp, 3, true, false);
        check(&mut seq, Button::OctaveDown, 2, true, true);
        seq.save = SaveStatus::Saving;
        check(&mut seq, Button::OctaveDown, 2, false, false);
        seq.save = SaveStatus::Clean;
        seq.choose(Part::Bass, Slot::at(2));
        check(&mut seq, Button::OctaveUp, 0, false, false);
        check(&mut seq, Button::OctaveDown, 0, false, false);
    }

    #[test]
    fn quick_mixer_borrows_pitch_and_the_chord_never_turns_a_page() {
        use fm1_controls::Scan;
        let mut nav = Navigation::INITIAL;
        let mut seq = Sequencer::INITIAL;
        let mut piano = Piano::<1>::new();
        nav.press(PageButton::Fx);
        let beat = nav.view;
        let down = Button::OctaveDown.into();
        let up = Button::OctaveUp.into();
        nav.octave_keys(
            &Scan::from_switches(&[], &[down]),
            &mut seq,
            &mut piano,
            true,
            false,
        );
        assert_eq!(piano.octave, -1);
        let chord = Scan::from_switches(&[], &[down, up]);
        nav.octave_keys(&chord, &mut seq, &mut piano, false, false);
        assert_eq!(nav.view, beat);
        assert_eq!(piano.octave, -1);
        nav.press(PageButton::Home);
        nav.octave_keys(&chord, &mut seq, &mut piano, false, false);
        assert_eq!(piano.octave, 0);
    }

    #[test]
    fn octave_blinks_have_equal_halves_in_both_directions() {
        let mut buttons = page_buttons(&Navigation::INITIAL);
        let mut leds = Leds::default();
        for (octave, half) in [(1, 64), (2, 32), (3, 16)] {
            for tick in 0..128 {
                buttons.render(&mut leds, tick, None, octave);
                assert_eq!(leds.is_on(Button::OctaveUp), tick / half % 2 == 0);
                assert!(leds.is_on(Button::OctaveDown));
                buttons.render(&mut leds, tick, None, -octave);
                assert_eq!(leds.is_on(Button::OctaveDown), tick / half % 2 == 0);
                assert!(leds.is_on(Button::OctaveUp));
            }
        }
    }

    #[test]
    fn page_keys_work_in_the_dark_interval_and_home_always_has_a_destination() {
        let mut nav = Navigation::INITIAL;
        let mut buttons = page_buttons(&nav);
        let mut leds = Leds::default();
        buttons.render(&mut leds, 0, None, 0);
        assert_eq!(nav.part(), Part::Bass);
        assert_eq!(leds.play(), PlayLedState::Red);
        for b in Button::ALL {
            assert!(leds.is_on(b), "{b:?}");
        }

        for view in [View::BeatFx(BeatEffect::Echo), View::Scope] {
            let fx = Button::Fx.into();
            buttons
                .actions
                .update(&fm1_controls::Scan::from_switches(&[], &[fx]));
            let press = buttons.page_press(&nav, 0);
            assert_eq!(press.is_none(), nav.view == View::Scope);
            buttons
                .actions
                .update(&fm1_controls::Scan::from_switches(&[fx], &[]));
            let release = buttons.page_press(&nav, 59);
            assert_eq!(release.is_some(), nav.view == View::Scope);
            nav.press(
                press
                    .or(release)
                    .expect("FX remains bound throughout the blink"),
            );
            assert_eq!(nav.view, view);
            buttons.bind(
                &nav,
                &Sequencer::INITIAL,
                false,
                None,
                Recording::Idle,
                false,
            );
            buttons.render(&mut leds, 125, None, 0);
            assert_eq!(leds.is_on(Button::Fx), view == View::Scope);
            assert!(leds.is_on(Button::Home));
            assert!(leds.is_on(Button::Glo));
        }
        assert!(nav.at_instrument_home());
    }

    #[test]
    fn one_fx_press_leaves_either_pane_and_its_release_stays_on_the_scope() {
        use fm1_controls::Scan;
        let fx = [Button::Fx.into()];
        for insert in [None, Some(0), Some(1)] {
            let mut nav = Navigation::INITIAL;
            nav.press(PageButton::Fx);
            nav.turn(2, 1);
            let beat = nav.view;
            if let Some(detents) = insert {
                nav.press(PageButton::Edit);
                nav.turn(detents, 0);
            }
            let slot = nav.insert_slot();
            let mut buttons = page_buttons(&nav);
            buttons.actions.update(&Scan::from_switches(&[], &fx));
            nav.press(buttons.page_press(&nav, 0).expect("immediate FX close"));
            assert!(nav.at_instrument_home());
            assert_eq!(nav.focus, Channel::Two);
            buttons.bind(
                &nav,
                &Sequencer::INITIAL,
                false,
                None,
                Recording::Idle,
                false,
            );

            // The scope binds a long press to the visualizer. Closing FX
            // must consume the original press, even across that deadline.
            buttons.actions.update(&Scan::from_switches(&fx, &fx));
            assert_eq!(buttons.page_press(&nav, 60), None);
            buttons.actions.update(&Scan::from_switches(&fx, &[]));
            assert_eq!(buttons.page_press(&nav, 61), None);
            buttons.actions.update(&Scan::from_switches(&[], &fx));
            assert_eq!(buttons.page_press(&nav, 62), None);
            buttons.actions.update(&Scan::from_switches(&fx, &[]));
            nav.press(buttons.page_press(&nav, 63).expect("fresh FX tap"));
            assert_eq!(nav.view, beat);
            nav.press(PageButton::Edit);
            assert_eq!((nav.view, nav.insert_slot()), (View::Fx, slot));
        }
    }

    #[test]
    fn home_lamp_survives_deselecting_a_device_and_an_insert() {
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::Fx);
        nav.press(PageButton::Edit);
        nav.turn(1, 0);
        nav.press(PageButton::Glo);
        nav.turn(-1, 0);
        assert_eq!(nav.view, View::MasterFx(Some(Device::Dynamics)));
        for (view, slot, master) in [
            (View::MasterFx(None), None, true),
            (View::Fx, Some(0), false),
            (View::Fx, None, false),
        ] {
            nav.press(PageButton::Home);
            let buttons = page_buttons(&nav);
            assert_eq!((nav.view, nav.insert_slot()), (view, slot));
            assert_eq!(
                buttons.actions[Id::Home].animation(),
                Some(Animation::Steady)
            );
            assert_eq!(
                buttons.actions[Id::Fx].animation(),
                Some(Animation::Blink(Rate::Slow))
            );
            assert_eq!(
                buttons.actions[Id::Glo].animation(),
                Some(if master {
                    Animation::Blink(Rate::Slow)
                } else {
                    Animation::Steady
                })
            );
        }
        nav.press(PageButton::Home);
        assert!(nav.at_instrument_home());
        assert_eq!(
            page_buttons(&nav).actions[Id::Fx].animation(),
            Some(Animation::Steady)
        );
    }

    #[test]
    fn changing_pages_moves_the_blink_and_rebinds_held_edit_without_an_edge() {
        use fm1_controls::Scan;
        let mut nav = Navigation::INITIAL;
        let mut buttons = page_buttons(&nav);
        let mut leds = Leds::default();
        let edit = Button::Edit.into();
        let mut previous = &[][..];
        let held = [edit];
        for (page, active, can_edit) in [
            (PageButton::Env, Some(Id::Env), false),
            (PageButton::Lfo, Some(Id::Lfo), false),
            (PageButton::Arp, Some(Id::Arp), false),
            (PageButton::Seq, None, true),
            (PageButton::Glo, Some(Id::Glo), true),
        ] {
            nav.press(page);
            buttons.bind(
                &nav,
                &Sequencer::INITIAL,
                false,
                None,
                Recording::Idle,
                false,
            );
            buttons
                .actions
                .update(&Scan::from_switches(previous, &held));
            previous = &held;
            buttons.render(&mut leds, 125, None, 0);
            for id in [
                Id::Fx,
                Id::Env,
                Id::Lfo,
                Id::Arp,
                Id::Seq,
                Id::Glo,
                Id::Home,
            ] {
                assert_eq!(
                    leds.is_on(Button::from(id)),
                    active != Some(id),
                    "{page:?} {id:?}"
                );
            }
            assert_eq!(leds.is_on(Button::Edit), can_edit);
            assert_eq!(buttons.actions[Id::Edit].is_down(), can_edit);
            assert!(!buttons.actions[Id::Edit].pressed());
        }
        let chord = [Button::Glo.into(), Button::Fx.into()];
        buttons.actions.update(&Scan::from_switches(&held, &chord));
        assert!(buttons.actions.chord_pressed(Id::Glo, Id::Fx));
    }

    #[test]
    fn play_follows_the_audio_quarter_and_saving_disables_both_channels() {
        use fm1_controls::Scan;
        let nav = Navigation::INITIAL;
        let mut seq = Sequencer::INITIAL;
        let mut buttons = Buttons::new();
        let mut leds = Leds::default();
        seq.transport.toggle();
        for phase in 0..=255 {
            let mut green = 0;
            for _ in 0..4 {
                buttons.actions.update(&Scan::default());
                buttons.bind(&nav, &seq, false, None, Recording::Idle, false);
                let mut image = buttons.render(&mut leds, 0, Some(phase), 0);
                image.advance(None, &mut DimPwm::default());
                assert_eq!(image.leds.play(), PlayLedState::Green);
                assert!(matches!(
                    leds.play(),
                    PlayLedState::Off | PlayLedState::Green
                ));
                green += u8::from(leds.play() == PlayLedState::Green);
                assert!(leds.is_on(Button::Seq));
            }
            assert!((3..=4).contains(&green));
            if phase == 0 {
                assert_eq!(green, 4);
            }
        }

        // Hold the trough for a complete duty cycle.
        let green = (0..128)
            .filter(|_| {
                buttons.render(&mut leds, 0, Some(128), 0);
                leds.play() == PlayLedState::Green
            })
            .count();
        assert_eq!(green, 100);

        for _ in 0..2 {
            seq.save = SaveStatus::Saving;
            buttons.bind(&nav, &seq, false, None, Recording::Idle, false);
            buttons
                .actions
                .update(&Scan::from_switches(&[], &[Button::Play.into()]));
            let mut image = buttons.render(&mut leds, 0, None, 0);
            image.advance(None, &mut DimPwm::default());
            assert_eq!(image.leds.play(), PlayLedState::Off);
            assert_eq!(leds.play(), PlayLedState::Off);
            assert!(!buttons.actions[Id::Play].pressed());
            seq.transport.toggle();
            seq.save = SaveStatus::Clean;
            buttons.bind(&nav, &seq, false, None, Recording::Idle, false);
            buttons.render(&mut leds, 0, None, 0);
            assert_eq!(
                leds.play(),
                if seq.transport.playing() {
                    PlayLedState::Green
                } else {
                    PlayLedState::Red
                }
            );
        }
    }

    #[test]
    fn jam_store_does_not_write_flash_and_a_solo_save_waits_for_audio() {
        let mut save = SaveButton::default();
        save.update(true, true, false);
        assert!(!save.take_request(true));
        save.cancel_hold();
        save.update(true, false, true);
        assert!(!save.take_request(true));
        save.update(true, true, false);
        save.update(true, false, true);
        assert!(!save.take_request(false));
        assert!(save.take_request(true));
        assert!(!save.take_request(true));
        save.update(false, true, false);
        assert!(save.take_request(true));
    }

    #[test]
    fn the_save_chord_has_separate_launch_and_store_keys() {
        for (id, (lo, hi)) in (0..4).zip([0, 2, 4, 6].into_iter().zip([7, 9, 11, 12])) {
            for save in [false, true] {
                assert_eq!(SceneKey::from_key(lo, save), Some(SceneKey::Launch(id)));
                assert_eq!(
                    SceneKey::from_key(hi, save),
                    save.then_some(SceneKey::Store(id))
                );
            }
        }
        for key in [1, 3, 5, 8, 10, 13, 26] {
            assert_eq!(SceneKey::from_key(key, true), None);
        }
    }

    #[test]
    fn pattern_edit_hold_fires_once_and_a_short_press_still_taps() {
        let mut edit = EditButton::default();
        let start = u32::MAX - 20;
        assert_eq!(edit.update(true, true, true, start), None);
        assert_eq!(edit.update(true, false, true, 38), None); // 59 ticks
        assert_eq!(edit.update(true, false, false, 38), Some(PageButton::Edit));
        assert_eq!(edit.update(true, true, true, start), None);
        assert_eq!(
            edit.update(true, false, true, 39),
            Some(PageButton::HoldEdit)
        );
        assert_eq!(edit.update(false, false, true, 40), None);
        assert_eq!(edit.update(false, false, false, 41), None);
        assert_eq!(edit.update(false, true, true, 42), Some(PageButton::Edit));
        assert_eq!(edit.update(true, false, false, 45), None);

        // Navigating away during the hold cancels the pending tap and long press.
        assert_eq!(edit.update(true, true, true, 50), None);
        assert_eq!(edit.update(false, false, true, 51), None);
        assert_eq!(edit.update(true, false, true, 115), None);
        assert_eq!(edit.update(true, false, false, 116), None);
    }

    #[test]
    fn edit_owns_the_first_and_last_turn_even_on_a_quick_swap() {
        for view in [View::Scope, View::Mixer, View::Channel] {
            let mut edit = EditButton::default();
            let mut nav = Navigation {
                view,
                focus: Channel::Two,
                ..Navigation::INITIAL
            };
            let mut presets = 1;
            assert_eq!(
                edit.assignment(&mut nav, true, true, u32::MAX, &mut presets),
                None
            );
            nav.turn(0, presets);
            nav.poll_pickers(u32::MAX, true, false);
            assert_eq!(nav.instrument_swap, Some(Part::Tr808));
            assert_eq!(nav.part(), Part::Bass);

            // Releasing before the 200 ms preview applies both turns once.
            assert_eq!(
                edit.assignment(&mut nav, false, false, 2, &mut presets),
                None
            );
            assert_eq!(presets, 0);
            assert_eq!(
                (nav.view, nav.focus, nav.part()),
                (view, Channel::Two, Part::Tr909)
            );
            assert_eq!(nav.rack.assignments[1].generation, 1);
            assert_eq!(nav.picker_feedback, None);
            assert_eq!(nav.preset_role(), PresetRole::Channel);
            nav.turn(0, 1);
            assert_eq!(nav.focus, Channel::Three);
        }
    }

    #[test]
    fn only_an_unused_edit_tap_opens_the_local_editor() {
        for (view, part, local) in [
            (View::Scope, Part::Guitar, View::VoiceMode),
            (View::Scope, Part::Sampler, View::SampleEdit),
            (View::Mixer, Part::Bass, View::Clipboard),
            (View::Channel, Part::Bass, View::Clipboard),
        ] {
            for (delta, release) in [(0, 5), (0, 60), (1, 5)] {
                let mut edit = EditButton::default();
                let mut nav = Navigation {
                    view,
                    ..Navigation::INITIAL
                };
                nav.rack.assignments[0] = Assignment::new(part);
                assert_eq!(edit.assignment(&mut nav, true, true, 0, &mut 0), None);
                assert_eq!(nav.instrument_swap, Some(part));
                for mut presets in [delta, -delta] {
                    assert_eq!(
                        edit.assignment(&mut nav, false, true, 1, &mut presets),
                        None
                    );
                    nav.turn(0, presets);
                }
                if let Some(button) = edit.assignment(&mut nav, false, false, release, &mut 0) {
                    nav.press(button);
                }
                assert_eq!(
                    nav.view,
                    if delta == 0 && release < 60 {
                        local
                    } else {
                        view
                    }
                );
                assert_eq!(nav.instrument_swap, None);
                assert_eq!(nav.rack.assignments[0], Assignment::new(part));
            }
        }
    }

    #[test]
    fn sel_hold_solos_once_and_a_second_press_restores_the_mix() {
        let mut nav = Navigation::INITIAL;
        let mut sel = SelButton::default();
        let view = View::Mixer;
        let start = u32::MAX - 20;
        assert!(!sel.select(&mut nav, view, true, true, start));
        assert!(!sel.select(&mut nav, view, false, true, 38));
        assert_eq!(nav.solo, None);
        assert!(!sel.select(&mut nav, view, false, true, 39));
        assert_eq!(nav.solo, Some(Channel::One));
        assert!(!sel.select(&mut nav, view, false, false, 45));
        nav.focus = Channel::Two;
        assert!(!sel.select(&mut nav, view, true, true, 50));
        assert!(!sel.select(&mut nav, view, false, false, 110));
        assert_eq!(nav.solo, Some(Channel::Two));
        assert!(!sel.select(&mut nav, view, true, true, 111));
        assert_eq!(nav.solo, None);
        assert!(!sel.select(&mut nav, view, false, true, 190));
        assert!(!sel.select(&mut nav, view, false, false, 191));
    }

    #[test]
    fn scope_source_chord_and_solo_leave_pattern_ownership_alone() {
        let mut nav = Navigation::INITIAL;
        let mut seq = Sequencer::INITIAL;
        let mut sel = SelButton::default();
        // The switches may debounce a sweep apart. HOME completes the chord
        // before the pending SEL tap can change the sequence.
        assert!(!sel.scope(&mut nav, &mut seq, false, true, true, 0));
        assert!(sel.scope(&mut nav, &mut seq, true, false, true, 1));
        assert!(!sel.scope(&mut nav, &mut seq, false, false, true, 61));
        assert!(!sel.scope(&mut nav, &mut seq, false, false, false, 65));
        assert_eq!(nav.solo, None);

        // Hold to solo, then change the source with HOME held and tap to exit.
        assert!(!sel.scope(&mut nav, &mut seq, false, true, true, 70));
        assert!(!sel.scope(&mut nav, &mut seq, false, false, false, 130));
        assert_eq!(nav.solo, Some(nav.focus));
        assert!(sel.scope(&mut nav, &mut seq, true, true, true, 140));
        assert!(!sel.scope(&mut nav, &mut seq, false, false, false, 141));
        assert_eq!(nav.solo, Some(nav.focus));
        assert!(!sel.scope(&mut nav, &mut seq, false, true, true, 142));
        assert_eq!(nav.solo, None);
        assert_eq!(seq.enabled, [true; CHANNELS]);
    }

    #[test]
    fn sel_tap_belongs_to_the_page_and_channel_where_it_started() {
        let mut nav = Navigation::INITIAL;
        let mut sel = SelButton::default();
        for view in [View::Scope, View::Mixer, View::Channel] {
            assert!(!sel.select(&mut nav, view, true, true, 0));
            assert!(sel.select(&mut nav, view, false, false, 59));
            assert!(!sel.select(&mut nav, view, false, false, 60));
        }
        assert!(!sel.select(&mut nav, View::Mixer, true, true, 70));
        assert!(!sel.select(&mut nav, View::Scope, false, false, 72));
        assert!(!sel.select(&mut nav, View::Scope, true, true, 75));
        nav.focus = Channel::Three;
        assert!(!sel.select(&mut nav, View::Scope, false, true, 135));
        assert_eq!(nav.solo, None);
        assert!(sel.select(&mut nav, View::Sequencer, true, true, 140));
    }

    #[test]
    fn audition_stays_on_its_original_channel_and_view() {
        for view in [View::Scope, View::Mixer, View::Channel] {
            for ch in Channel::ALL {
                let mut nav = Navigation::INITIAL;
                nav.view = view;
                nav.focus = ch;
                let mut expected = nav.rack.assignments;
                nav.press(PageButton::HoldEdit);
                for delta in [1, -2, 10, i8::MIN, i8::MAX] {
                    let previous = expected;
                    let slot = &mut expected[ch.index()];
                    let mut part = slot.part;
                    part.turn(delta);
                    if part != slot.part {
                        slot.part = part;
                        slot.generation += 1;
                    }
                    // SELECT must not move the destination strip while auditioning.
                    nav.turn(1, delta);
                    nav.poll_pickers(0, true, false);
                    assert_eq!(nav.rack.assignments, previous);
                    nav.poll_pickers(20, false, false);
                    assert_eq!(nav.rack.assignments, expected);
                    assert_eq!(
                        (nav.focus, nav.view, nav.preset_role()),
                        (ch, view, PresetRole::Audition(part))
                    );
                }
                nav.press(PageButton::Edit);
                assert_eq!(nav.instrument_swap, None);
                assert_eq!((nav.view, nav.preset_role()), (view, PresetRole::Channel));
                nav.turn(0, 1);
                assert_ne!(nav.focus, ch);
                assert_eq!(nav.rack.assignments, expected);
                if view.is_mixer() {
                    nav.press(PageButton::Edit);
                    assert_eq!(nav.view, View::Clipboard);
                }
            }
        }
    }

    #[test]
    fn audition_settles_only_the_last_detent_and_keeps_browsing() {
        let mut nav = Navigation::INITIAL;
        let original = nav.rack.assignments;
        nav.press(PageButton::HoldEdit);
        // Overshoot the 808, then back up across the wrapping 100 Hz clock.
        for (delta, now, name) in [
            (1, u32::MAX - 12, Part::Tr808),
            (1, u32::MAX - 4, Part::Tr909),
            (-1, 5, Part::Tr808),
        ] {
            nav.turn(0, delta);
            nav.poll_pickers(now, true, false);
            assert_eq!(nav.instrument_swap, Some(name));
            assert_eq!(nav.rack.assignments, original);
        }
        nav.poll_pickers(24, false, false);
        assert_eq!(nav.rack.assignments, original);
        nav.poll_pickers(25, false, false);
        // The picker stays up after the sound changes.
        assert_eq!(nav.picker_feedback.map(|feedback| feedback.since), Some(5));
        let loaded = nav.rack.assignments;
        assert_eq!(
            loaded[0],
            Assignment {
                part: Part::Tr808,
                generation: 1
            }
        );
        assert_eq!(loaded[1..], original[1..]);
        assert_eq!(nav.preset_role(), PresetRole::Audition(Part::Tr808));

        // Reversing back to the live sound leaves its playing voice and settings intact.
        nav.turn(0, 1);
        nav.poll_pickers(50, true, false);
        nav.turn(0, -1);
        nav.poll_pickers(55, true, false);
        nav.poll_pickers(300, false, false);
        assert_eq!(nav.picker_feedback, None);
        assert_eq!(nav.rack.assignments, loaded);
        // EDIT takes the displayed choice even a single tick after the detent.
        nav.turn(0, -1);
        nav.poll_pickers(310, true, false);
        nav.press(PageButton::Edit);
        assert_eq!(
            nav.rack.assignments[0],
            Assignment {
                part: Part::Bass,
                generation: 2
            }
        );
        assert_eq!(
            (nav.view, nav.preset_role()),
            (View::Scope, PresetRole::Channel)
        );
        nav.poll_pickers(311, false, false);
        nav.turn(0, 1);
        nav.poll_pickers(500, false, false);
        assert_eq!(nav.focus, Channel::Two);
        assert_eq!(nav.rack.assignments[1..], original[1..]);
    }

    #[test]
    fn every_instrument_keeps_its_tap_editor_and_can_open_beat_fx() {
        for part in Part::ALL {
            let mut nav = Navigation::INITIAL;
            nav.rack.assignments[0] = Assignment::new(part);
            nav.press(PageButton::Edit);
            assert_eq!(nav.view, View::editor(part));
            assert_eq!(nav.instrument_swap, None);
            nav.press(PageButton::Home);
            nav.press(PageButton::HoldEdit);
            nav.press(PageButton::Fx);
            assert_eq!(nav.instrument_swap, None);
            assert_eq!(nav.view, View::BeatFx(BeatEffect::Echo));
            nav.press(PageButton::Edit);
            nav.turn(1, 0);
            assert!(nav.insert_slot().is_some());
            nav.press(PageButton::Edit);
            assert_eq!(nav.view, View::BeatFx(BeatEffect::Echo));
            nav.press(PageButton::Home);
            assert_eq!(nav.view, View::Scope);
            nav.press(PageButton::Fx);
            nav.press(PageButton::Glo);
            nav.turn(1, 0);
            let rack = nav.view;
            nav.press(PageButton::Edit);
            assert_eq!(nav.view, View::BeatFx(BeatEffect::Echo));
            nav.press(PageButton::Home);
            assert_eq!(nav.view, rack);
        }
    }

    #[test]
    fn only_waveform_pages_request_audio_samples() {
        for view in [
            View::Scope,
            View::Fx,
            View::BeatFx(BeatEffect::Echo),
            View::BeatFx(BeatEffect::Flanger),
            View::BeatFx(BeatEffect::Slicer),
            View::BeatFx(BeatEffect::Filter),
            View::Envelope,
            View::Arp,
            View::Mixer,
            View::Channel,
            View::MasterFx(None),
            View::Sequencer,
        ] {
            assert_eq!(
                view.shows_trace(Part::Bass),
                matches!(view, View::Scope | View::Fx | View::BeatFx(_))
            );
            assert_eq!(
                view.shows_trace(Part::Tr909),
                matches!(view, View::Scope | View::Fx | View::BeatFx(_))
            );
        }
    }

    #[test]
    fn presets_keep_the_channel_page_across_duplicate_parts_and_drum_kits() {
        for (button, view) in [
            (PageButton::Fx, View::BeatFx(BeatEffect::Echo)),
            (PageButton::Env, View::Envelope),
            (PageButton::Lfo, View::Lfo),
            (PageButton::Arp, View::Arp),
            (PageButton::Seq, View::Sequencer),
        ] {
            let mut nav = Navigation::INITIAL;
            nav.press(button);
            for channel in [Channel::Two, Channel::Three, Channel::Four, Channel::One] {
                nav.turn(0, 1);
                assert_eq!((nav.focus, nav.view), (channel, view));
                assert_eq!(nav.preset_role(), PresetRole::Channel);
            }
            nav.turn(0, -1);
            assert_eq!((nav.focus, nav.view), (Channel::Four, view));
        }
    }

    #[test]
    fn seq_and_d5_stay_lit_while_the_first_bass_pattern_blinks() {
        let mut nav = Navigation::INITIAL;
        assert_eq!(nav.part(), Part::Bass);
        nav.press(PageButton::Seq);
        let mut leds = Leds::default();
        let d5 = PianoKey::WHITE[12];
        assert_eq!(d5.midi_note(), 74);

        // SEQ and D5 share a scan column. Neither should follow slot 1's
        // blink, even when that column is lit on successive sweeps.
        let mut buttons = page_buttons(&nav);
        for now in [0, 1 << 22, 1 << 23] {
            buttons.render(&mut leds, 125, None, 0);
            pattern_lamps(&mut leds, Slot::FIRST, Slot::FIRST, None, now);
            assert!(leds.is_on(Button::Seq));
            assert!(leds.is_on(d5));
            assert_eq!(leds.is_on(PianoKey::WHITE[0]), now != 1 << 22);
        }

        // D5 can still blink deliberately when the player selects slot 13.
        let selected = Slot::at(12);
        pattern_lamps(&mut leds, selected, selected, None, 1 << 22);
        assert!(!leds.is_on(d5));
        assert!(leds.is_on(Button::Seq));
    }

    #[test]
    fn pattern_press_goes_dark_then_lights_even_across_clock_wrap() {
        let start = u32::MAX - 4;
        let mut since = Some(start);
        for (age, lamp) in [(0, false), (9, false), (10, true), (19, true)] {
            assert_eq!(
                pattern_press_lamp(&mut since, start.wrapping_add(age)),
                Some(lamp)
            );
        }
        assert_eq!(pattern_press_lamp(&mut since, start.wrapping_add(20)), None);
        assert_eq!(pattern_press_lamp(&mut since, start), None);
    }

    #[test]
    fn bass_select_enters_the_lower_row_in_both_views() {
        for view in [View::Scope, View::Envelope] {
            let idle = Navigation {
                view,
                ..Navigation::INITIAL
            };
            let mut nav = idle;
            nav.turn(1, 0);
            assert_eq!(nav.bass_knob(), Some(Knob::Overdrive));
            nav.turn(1, 0);
            assert_eq!(nav.bass_knob(), Some(Knob::Attack));
            let mut batched = idle;
            batched.turn(2, 0);
            assert_eq!(batched.bass_control(), nav.bass_control());
            nav.turn(-1, 0);
            assert_eq!(nav.bass_knob(), Some(Knob::Overdrive));
            let mut reverse = idle;
            reverse.turn(-1, 0);
            assert_eq!(reverse.bass_control(), Some(Control::Waveform));
        }
    }

    #[test]
    fn bass_selection_wraps_and_belongs_to_the_current_channel_and_page() {
        let mut nav = Navigation::INITIAL;
        nav.turn(0, 0);
        assert_eq!(nav.bass_knob(), None);
        nav.turn(-1, 0);
        assert_eq!(nav.bass_control(), Some(Control::Waveform));
        nav.turn(i8::MIN, 0);
        assert_eq!(nav.bass_knob(), Some(Knob::Cutoff));
        nav.turn(i8::MAX, 0);
        assert_eq!(nav.bass_control(), Some(Control::Muffler));
        nav.turn(2, 0);
        assert_eq!(nav.bass_knob(), Some(Knob::Tuning));

        nav.turn(0, 1);
        assert_eq!((nav.part(), nav.bass_knob()), (Part::Bass, None));
        nav.turn(5, 0);
        assert_eq!(nav.bass_knob(), Some(Knob::Tuning));
        nav.press(PageButton::Env);
        assert_eq!((nav.view, nav.bass_knob()), (View::Envelope, None));
        nav.turn(-5, 0);
        assert_eq!(nav.bass_knob(), Some(Knob::Accent));
        nav.press(PageButton::Home);
        assert_eq!((nav.view, nav.bass_knob()), (View::Envelope, None));
        nav.press(PageButton::Home);
        assert_eq!((nav.view, nav.bass_knob()), (View::Scope, None));

        nav.turn(1, 0);
        nav.press(PageButton::Fx);
        nav.press(PageButton::Edit);
        nav.turn(1, 0);
        assert_eq!((nav.view, nav.bass_knob()), (View::Fx, None));
        nav.press(PageButton::Home); // Deselect the insert first.
        nav.press(PageButton::Home);
        nav.turn(0, 1);
        nav.turn(1, 0);
        assert_eq!((nav.part(), nav.bass_knob()), (Part::Tr808, None));
    }

    #[test]
    fn channel_feedback_follows_the_last_turn_across_clock_wrap() {
        let start = u32::MAX - 15;
        let mut nav = Navigation::INITIAL;
        nav.turn(0, 2);
        nav.poll_pickers(start, true, false);
        assert_eq!(nav.focus, Channel::Three);
        let last = start.wrapping_add(21);
        nav.turn(0, -1);
        nav.poll_pickers(last, true, false);
        assert_eq!(nav.focus, Channel::Two);
        nav.poll_pickers(last.wrapping_add(74), false, false);
        assert_eq!(nav.picker_feedback.map(|f| f.since), Some(last));
        nav.poll_pickers(last.wrapping_add(75), false, false);
        assert_eq!(nav.picker_feedback, None);
        assert_eq!(nav.focus, Channel::Two);
    }

    #[test]
    fn instrument_and_insert_choosers_keep_their_longer_timeout() {
        let since = u32::MAX - 20;
        for role in [PresetRole::Audition(Part::Tr808), PresetRole::Insert(0)] {
            assert!(preset_feedback_visible(since, since, role));
            assert!(preset_feedback_visible(since, 78, role));
            assert!(!preset_feedback_visible(since, 79, role));
        }
    }

    #[test]
    fn both_button_orders_reach_the_same_rack_and_home_retraces_the_route() {
        for (first, second, parent) in [
            (PageButton::Glo, PageButton::Fx, View::Mixer),
            (
                PageButton::Fx,
                PageButton::Glo,
                View::BeatFx(BeatEffect::Echo),
            ),
        ] {
            let mut nav = Navigation::INITIAL;
            nav.press(first);
            assert_eq!(nav.view, parent);
            nav.press(second);
            assert_eq!(nav.view, View::MasterFx(None));
            nav.press(PageButton::GlobalFx); // Second edge of a held GLO + FX chord.
            assert_eq!(nav.view, View::MasterFx(None));
            nav.turn(-1, 0);
            assert_eq!(nav.view, View::MasterFx(Some(Device::Dynamics)));
            for row in Device::ALL {
                nav.turn(1, 0);
                assert_eq!(nav.view, View::MasterFx(Some(row)));
            }
            nav.press(PageButton::Home);
            assert_eq!(nav.view, View::MasterFx(None));
            nav.press(PageButton::Home);
            assert_eq!(nav.view, parent);
            assert_eq!(nav.focus, Channel::One);
        }
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::GlobalFx);
        nav.turn(3, 0);
        assert_eq!(nav.view, View::MasterFx(Some(Device::Eq)));
    }

    #[test]
    fn leaving_the_global_rack_toggles_only_the_button_pressed() {
        for parent in [
            View::Mixer,
            View::Channel,
            View::Fx,
            View::BeatFx(BeatEffect::Echo),
        ] {
            for selected in [false, true] {
                let mut nav = Navigation::INITIAL;
                nav.focus = Channel::Two;
                nav.view = parent;
                nav.press(if parent.is_mixer() {
                    PageButton::Fx
                } else {
                    PageButton::Glo
                });
                if selected {
                    nav.turn(1, 0);
                }
                let mut glo_off = nav;
                nav.press(PageButton::Fx);
                assert_eq!(
                    nav.view,
                    if parent == View::Channel {
                        View::Channel
                    } else {
                        View::Mixer
                    }
                );
                assert_eq!(nav.focus, Channel::Two);
                glo_off.press(PageButton::Glo);
                assert_eq!(
                    glo_off.view,
                    if parent == View::Fx {
                        View::Fx
                    } else {
                        View::BeatFx(BeatEffect::Echo)
                    }
                );
                assert_eq!(glo_off.focus, Channel::Two);
            }
        }
    }

    #[test]
    fn edit_switches_fx_banks_without_moving_channels_or_losing_either_cursor() {
        for initial in [
            View::Scope,
            View::Envelope,
            View::Lfo,
            View::Arp,
            View::VoiceMode,
            View::SampleEdit,
            View::Sequencer,
        ] {
            let mut nav = Navigation::INITIAL;
            nav.view = initial;
            let inserts = nav.insert_kinds;
            nav.press(PageButton::Fx);
            assert_eq!(nav.view, View::BeatFx(BeatEffect::Echo));
            nav.turn(2, 0);
            nav.press(PageButton::Edit);
            assert_eq!((nav.view, nav.insert_slot()), (View::Fx, None));
            nav.turn(-1, 0);
            assert_eq!(nav.insert_slot(), Some(1));
            nav.press(PageButton::Edit);
            assert_eq!(nav.view, View::BeatFx(BeatEffect::Slicer));
            for channel in [Channel::Two, Channel::Three, Channel::Four, Channel::One] {
                nav.turn(0, 1);
                assert_eq!(
                    (nav.view, nav.focus),
                    (View::BeatFx(BeatEffect::Slicer), channel)
                );
                nav.press(PageButton::Edit);
                assert_eq!((nav.focus, nav.insert_slot()), (channel, Some(1)));
                nav.press(PageButton::Edit);
                assert_eq!(nav.view, View::BeatFx(BeatEffect::Slicer));
            }
            assert_eq!(nav.insert_kinds, inserts);
            nav.press(PageButton::Home); // Hidden insert cursor does not consume HOME.
            assert_eq!(nav.view, View::Scope);
            nav.press(PageButton::Fx);
            assert_eq!(nav.view, View::BeatFx(BeatEffect::Slicer));
            nav.press(PageButton::Edit);
            nav.press(PageButton::Home);
            assert_eq!((nav.view, nav.insert_slot()), (View::Fx, None));
            nav.press(PageButton::Home);
            assert_eq!(nav.view, View::Scope);
        }
    }

    #[test]
    fn master_edit_detour_unwinds_to_the_same_device_then_the_original_bank() {
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::Fx);
        nav.turn(1, 0);
        nav.press(PageButton::Glo);
        nav.turn(-1, 0);
        let device = View::MasterFx(Some(Device::Dynamics));
        assert_eq!(nav.view, device);
        nav.press(PageButton::Edit);
        nav.turn(1, 0); // Slicer.
        nav.press(PageButton::Edit);
        nav.turn(1, 0);
        let mut closed = nav;
        closed.press(PageButton::Fx);
        assert_eq!(closed.view, device);
        nav.press(PageButton::Home);
        assert_eq!((nav.view, nav.insert_slot()), (View::Fx, None));
        nav.press(PageButton::Home);
        assert_eq!(nav.view, device);
        nav.press(PageButton::Home);
        nav.press(PageButton::Home);
        assert_eq!(nav.view, View::BeatFx(BeatEffect::Slicer));
        nav.press(PageButton::Home);
        assert_eq!(nav.view, View::Scope);
    }

    #[test]
    fn beat_fx_selection_counts_detents_and_channel_focus_preserves_both_grids() {
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::Fx);
        assert_eq!(nav.view, View::BeatFx(BeatEffect::Echo));
        nav.turn(2, 0);
        assert_eq!(nav.view, View::BeatFx(BeatEffect::Slicer));
        nav.beat_pattern_mut().expect("Slicer grid").toggle(0);
        nav.turn(0, 1);
        assert_eq!(
            (nav.view, nav.focus),
            (View::BeatFx(BeatEffect::Slicer), Channel::Two)
        );
        assert!(nav.slicer_steps[1].active(0));
        nav.turn(1, 0);
        assert_eq!(nav.view, View::BeatFx(BeatEffect::Filter));
        assert!(nav.beat_pattern_mut().is_none());
        nav.turn(-1, 0);
        nav.turn(-1, -1);
        assert_eq!(
            (nav.view, nav.focus),
            (View::BeatFx(BeatEffect::Flanger), Channel::One)
        );
        assert!(nav.beat_pattern_mut().is_none());
        nav.turn(-8, 0);
        assert_eq!(nav.view, View::BeatFx(BeatEffect::Echo));
        assert!(nav.beat_steps[0].active(0));
        assert!(!nav.slicer_steps[0].active(0));
    }

    #[test]
    fn channel_fx_keeps_the_slot_across_channels_and_browses_effects_with_algorithm() {
        let mut nav = Navigation::INITIAL;
        let initial = nav.insert_kinds;
        nav.press(PageButton::Fx);
        nav.press(PageButton::Edit);
        nav.turn_algorithm(1); // Sends overview.
        nav.poll_pickers(0, false, true);
        assert_eq!(nav.insert_kinds, initial);
        assert_eq!(nav.picker_feedback, None);

        nav.turn(1, 0);
        nav.turn_algorithm(-1);
        nav.poll_pickers(1, false, true);
        assert_eq!(nav.preset_role(), PresetRole::Insert(0));
        assert_eq!(nav.insert_kinds[0], [InsertKind::Compressor; 2]);

        nav.turn(0, 2);
        nav.poll_pickers(2, true, false);
        assert_eq!((nav.focus, nav.insert_slot()), (Channel::Three, Some(0)));
        assert_eq!(nav.preset_role(), PresetRole::Channel);
        assert_eq!(nav.insert_kinds[2], initial[2]);

        nav.turn(1, 0);
        nav.turn_algorithm(1);
        nav.poll_pickers(3, false, true);
        assert_eq!(nav.preset_role(), PresetRole::Insert(1));
        assert_eq!(
            nav.insert_kinds[2],
            [InsertKind::None, InsertKind::Compressor]
        );
        assert_eq!(nav.insert_kinds[0], [InsertKind::Compressor; 2]);
        assert_eq!(nav.insert_kinds[1], initial[1]);
        assert_eq!(nav.insert_kinds[3], initial[3]);
        nav.poll_pickers(303, false, false);
        assert_eq!(nav.picker_feedback, None);
        nav.press(PageButton::Home);
        assert_eq!((nav.view, nav.insert_slot()), (View::Fx, None));
    }

    #[test]
    fn mixer_audition_cycles_in_alphabetical_display_order() {
        let parts = Part::ALL;
        assert!(parts.windows(2).all(|w| w[0].name() < w[1].name()));
        let mut nav = Navigation::INITIAL;
        nav.rack.assignments[0] = Assignment::new(parts[0]);
        nav.press(PageButton::Glo);
        nav.press(PageButton::HoldEdit);
        for &expected in parts.iter().cycle().skip(1).take(parts.len()) {
            nav.turn(0, 1);
            assert_eq!(nav.instrument_swap, Some(expected));
        }
        for &expected in parts.iter().rev() {
            nav.turn(0, -1);
            assert_eq!(nav.instrument_swap, Some(expected));
        }
    }

    #[test]
    fn presets_and_home_follow_the_mixer_hierarchy() {
        let mut nav = Navigation::SYNTH_RACK;
        nav.press(PageButton::Glo);
        nav.turn(0, 1);
        assert_eq!((nav.view, nav.focus), (View::Mixer, Channel::Two));
        assert_eq!(
            nav.rack.assignments,
            Navigation::SYNTH_RACK.rack.assignments
        );
        nav.turn(1, 0);
        assert_eq!((nav.view, nav.focus), (View::Channel, Channel::Two));
        nav.turn(0, 1);
        assert_eq!((nav.view, nav.focus), (View::Channel, Channel::Three));
        assert_eq!(
            nav.rack.assignments,
            Navigation::SYNTH_RACK.rack.assignments
        );
        nav.turn(1, 0);
        assert_eq!(nav.focus, Channel::Four);
        nav.press(PageButton::Home);
        assert_eq!((nav.view, nav.focus), (View::Mixer, Channel::Four));
        nav.press(PageButton::Home);
        assert_eq!(nav.view, View::Scope);
        nav.press(PageButton::Env);
        assert_eq!(nav.view, View::Envelope);
        nav.press(PageButton::Seq);
        nav.press(PageButton::Fx);
        assert_eq!(nav.view, View::BeatFx(BeatEffect::Echo));
        nav.turn(0, 1);
        assert_eq!(nav.focus, Channel::One);
    }
}
