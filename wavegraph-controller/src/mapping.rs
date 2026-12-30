//! Static MIDI dispatch and feedback compiled from `mappings/<brand>/<model>.toml`.

use crate::{
    Control, Deck, EqBand, Jog,
    panel::{ButtonLights, Buttons, FxPad, FxSelector, Input, PadMode},
};
use wavegraph_core::midi::MidiMessage;

/// BLE pad message recipes in diagnostic knob order.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
pub enum LedMethod {
    /// Group by deck and light pads at velocity 127.
    Grouped127,
    /// Alternate channels and light pads at velocity 127.
    Alternate127,
    /// Send explicit Note Off with velocity zero.
    NoteOff0,
    /// Send explicit Note Off with velocity 64.
    NoteOff64,
    /// Light the new selection before darkening the old one.
    OnFirst,
    /// Light pads at velocity one.
    Velocity1,
    /// Light pads at velocity 126.
    Velocity126,
    /// Keep the velocity of each binding and use Note On zero for off.
    Mapped,
}

impl LedMethod {
    /// Methods in the order offered by the diagnostic encoder.
    pub const ALL: [Self; 8] = [
        Self::Grouped127,
        Self::Alternate127,
        Self::NoteOff0,
        Self::NoteOff64,
        Self::OnFirst,
        Self::Velocity1,
        Self::Velocity126,
        Self::Mapped,
    ];

    /// Encode a mapped Note On pad lamp for either live use or a trial.
    #[must_use]
    pub fn encode(self, [status, note, value]: [u8; 3]) -> [u8; 3] {
        match (value, self) {
            (0, Self::NoteOff0) => [status & 0xef, note, 0],
            (0, Self::NoteOff64) => [status & 0xef, note, 64],
            (0, _) | (_, Self::Mapped) => [status, note, value],
            (_, Self::Velocity1) => [status, note, 1],
            (_, Self::Velocity126) => [status, note, 126],
            _ => [status, note, 127],
        }
    }
}

/// How much pad feedback to send after a live change.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
pub enum LedWrites {
    /// Send changes only.
    Changes,
    /// Repaint the affected pad bank.
    AllPads,
    /// Repeat changed pads once after a quiet interval.
    Repeat,
}

/// BLE lighting settings compiled from a controller mapping.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct PadLeds {
    /// Pad encoding and ordering.
    pub method: LedMethod,
    /// Pad update policy.
    pub writes: LedWrites,
    /// Minimum spacing in milliseconds, zero for bursts.
    pub gap_ms: u8,
    /// Diagnostic step time in milliseconds, zero for manual advance.
    pub dwell_ms: u16,
    /// Give changed pads priority during idle repair.
    pub changed_first: bool,
}

/// A two-deck MIDI mapping compiled into the application.
#[derive(Debug, Clone, Copy, Eq)]
pub struct Mapping {
    id: usize,
    names: &'static [&'static str],
    numbered: bool,
    ticks: u16,
    centered: bool,
    reverse_tempo: bool,
    leds: PadLeds,
    repair_interval_ms: u16,
    lamps: &'static [(Binding, [u8; 2], u8)],
}

impl PartialEq for Mapping {
    fn eq(&self, other: &Self) -> bool {
        // The build assigns each file a unique index. Comparing two
        // scan reports does not require comparing every lamp.
        self.id == other.id
    }
}

/// A mapped gesture, including the browser and hardware pad selectors.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Gesture {
    /// A player action accepted by the current button layout.
    Input(Input),
    /// Press the browser encoder.
    Select,
    /// Leave a directory or close the browser.
    Back,
    /// Release the FX selector without leaving the mode.
    FxRelease(Deck),
    /// Select a pad bank other than FX.
    LeaveFx(Deck),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Binding {
    Crossfader,
    Browse,
    Select,
    Back,
    Play(Deck),
    Cue(Deck),
    Sync(Deck),
    Load(Deck),
    Stutter(Deck),
    Rewind(Deck),
    Touch(Deck),
    ShiftTouch(Deck),
    HotCueMode(Deck),
    LoopMode(Deck),
    FxMode(Deck),
    OtherModes(Deck),
    HotCues(Deck, u8),
    ClearCues(Deck, u8),
    LoopPads(Deck, u8),
    FxPads(Deck, u8),
    FxSelectors(Deck, u8),
    Volume(Deck),
    Filter(Deck),
    Low(Deck),
    Mid(Deck),
    High(Deck),
    Tempo(Deck),
    Ring(Deck),
    Top(Deck),
    ShiftRing(Deck),
    ShiftTop(Deck),
}

impl Binding {
    // Identify the physical bank by the mode press that makes it visible.
    fn pad_bank(self) -> Option<Self> {
        match self {
            Self::HotCues(d, _) | Self::ClearCues(d, _) => Some(Self::HotCueMode(d)),
            Self::FxPads(d, _) | Self::FxSelectors(d, _) => Some(Self::FxMode(d)),
            Self::LoopPads(d, _) => Some(Self::LoopMode(d)),
            _ => None,
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/mappings.rs"));

// Sign-extend a validated seven-bit relative encoder value.
const fn signed_ticks(value: u8) -> i8 {
    i8::from_ne_bytes([value << 1]) >> 1
}

impl Mapping {
    /// Match a complete advertised name, ignoring ASCII case and separators.
    /// A mapping may also accept an explicit unit suffix from `_1` to `_16`.
    /// Unknown names return `None`. The default reference is the Mix Ultra
    /// compatibility mapping and should only be used for that model.
    #[must_use]
    pub fn from_ble_name(name: &[u8]) -> Option<&'static Self> {
        let name = name.strip_suffix(&[0]).unwrap_or(name).trim_ascii();
        // A model's literal name may itself end in a number.
        MAPPINGS
            .iter()
            .find(|map| map.matches_name(name))
            .or_else(|| {
                let base = match name {
                    [base @ .., b'_', b'1'..=b'9'] | [base @ .., b'_', b'1', b'0'..=b'6'] => base,
                    _ => return None,
                };
                MAPPINGS
                    .iter()
                    .find(|map| map.numbered && map.matches_name(base))
            })
    }

    fn matches_name(&self, name: &[u8]) -> bool {
        let compact = name
            .iter()
            .filter(|b| b.is_ascii_alphanumeric())
            .map(u8::to_ascii_lowercase);
        self.names
            .iter()
            .any(|candidate| compact.clone().eq(candidate.bytes()))
    }

    /// Could another controller's shortened name select this profile?
    /// A BLE host should allow time for a full scan response in that case.
    #[must_use]
    pub fn wait_for_full_name(&self) -> bool {
        MAPPINGS.iter().any(|other| {
            other != self
                && other
                    .names
                    .iter()
                    .any(|long| self.names.iter().any(|short| long.starts_with(short)))
        })
    }

    /// Nominal signed encoder ticks per full jog wheel revolution.
    #[must_use]
    pub const fn jog_ticks_per_turn(&self) -> u16 {
        self.ticks
    }

    const fn jog_delta(&self, value: u8) -> i8 {
        if self.centered {
            // A validated CC value is in 0..=127. Bias 64 represents
            // rest, so 63 and 65 are one step in opposite directions.
            value.cast_signed().saturating_sub(64)
        } else {
            signed_ticks(value)
        }
    }

    /// Whether the host should revisit unchanged lamps when the link is idle.
    #[must_use]
    pub const fn repair_leds(&self) -> bool {
        self.repair_interval_ms().is_some()
    }

    /// Minimum idle time between repair writes. Omission disables repair.
    #[must_use]
    pub const fn repair_interval_ms(&self) -> Option<core::num::NonZeroU16> {
        core::num::NonZeroU16::new(self.repair_interval_ms)
    }

    // Both release encodings share the binding of the press. Setting
    // bit 4 maps 0x8n to 0x9n and leaves 0x9n and 0xBn unchanged.
    pub(crate) const fn binding(&self, message: [u8; 3]) -> Option<(Binding, bool)> {
        let [status, number, _] = message;
        let down = match MidiMessage::decode(message) {
            Some(MidiMessage::Off(_)) => false,
            Some(_) => true,
            None => return None,
        };
        match lookup(self.id, [status | 0x10, number]) {
            Some(key) => Some((key, down)),
            None => None,
        }
    }

    /// Decode a bank selection, including reselection after reconnecting.
    /// This compatibility view reports LOOP as [`PadMode::Other`]. Use
    /// [`Self::refresh_pad_press`] to repaint all supported banks.
    #[must_use]
    pub const fn pad_mode_press(&self, message: [u8; 3]) -> Option<(Deck, PadMode)> {
        match self.binding(message) {
            Some((Binding::HotCueMode(d), true)) => Some((d, PadMode::HotCue)),
            Some((Binding::FxMode(d), true)) => Some((d, PadMode::Fx)),
            Some((Binding::LoopMode(d) | Binding::OtherModes(d), true)) => {
                Some((d, PadMode::Other))
            }
            _ => None,
        }
    }

    pub(crate) const fn raw(&self, message: [u8; 3]) -> Option<Gesture> {
        use Binding::*;
        let Some((key, down)) = self.binding(message) else {
            return None;
        };
        let value = message[2];
        let control = match key {
            Select if down => return Some(Gesture::Select),
            Back if down => return Some(Gesture::Back),
            HotCueMode(d) | LoopMode(d) | OtherModes(d) if down => {
                return Some(Gesture::LeaveFx(d));
            }
            FxMode(d) if !down => return Some(Gesture::FxRelease(d)),
            FxMode(d) => Control::Fx(d),
            Sync(d) if down => return Some(Gesture::Input(Input::Sync(d))),
            FxPads(d, slot) if down => {
                return Some(Gesture::Input(Input::FxPad(d, FxPad::ALL[slot as usize])));
            }
            Play(d) if down => Control::PlayPause(d),
            Stutter(d) if down => Control::Stutter(d),
            Load(d) if down => Control::Load(d),
            Rewind(d) if down => Control::Rewind(d),
            // Shift can change while the user holds a button.
            Cue(d) | Rewind(d) => Control::Cue(d, down),
            HotCues(deck, slot) | ClearCues(deck, slot) if down => Control::HotCue {
                deck,
                slot,
                clear: matches!(key, ClearCues(..)),
            },
            HotCues(deck, slot) | ClearCues(deck, slot) => Control::HotCueRelease { deck, slot },
            Touch(deck) | ShiftTouch(deck) | Ring(deck) | ShiftRing(deck) | Top(deck)
            | ShiftTop(deck) => Control::Jog {
                deck,
                shifted: matches!(key, ShiftTouch(_) | ShiftRing(_) | ShiftTop(_)),
                gesture: match key {
                    Touch(_) | ShiftTouch(_) => Jog::Touch(down),
                    Ring(_) | ShiftRing(_) => Jog::Ring(self.jog_delta(value)),
                    _ => Jog::Top(self.jog_delta(value)),
                },
            },
            Volume(d) => Control::Volume(d, value),
            Filter(d) => Control::Filter(d, value),
            Low(d) => Control::Eq(d, EqBand::Low, value),
            Mid(d) => Control::Eq(d, EqBand::Mid, value),
            High(d) => Control::Eq(d, EqBand::High, value),
            // Reflect a fader whose positive end sends 127. Both center
            // codes (63 and 64) should resolve to DJFM's neutral 64.
            Tempo(d) if self.reverse_tempo && value != 64 => {
                Control::Tempo(d, 127_u8.saturating_sub(value))
            }
            Tempo(d) => Control::Tempo(d, value),
            Crossfader => Control::Crossfader(value),
            Browse if value != 0 => Control::Browse(signed_ticks(value)),
            _ => return None,
        };
        Some(Gesture::Input(Input::Control(control)))
    }

    /// Filter presses using the same live bindings as the feedback snapshot.
    /// Releases always pass through, even after a layout change.
    #[must_use]
    pub fn decode(&self, buttons: &Buttons, message: [u8; 3]) -> Option<Gesture> {
        let gesture = self.raw(message)?;
        if let Gesture::Input(input) = gesture {
            buttons.accept(input)?;
        }
        Some(gesture)
    }

    /// Decode a press on the optional algorithm row. Consult this when
    /// [`Self::decode`] returns `None`. A row must be registered for both
    /// input and feedback with [`Buttons::bind_fx_selectors`].
    #[must_use]
    pub fn fx_selector_press(
        &self,
        buttons: &Buttons,
        message: [u8; 3],
    ) -> Option<(Deck, FxSelector)> {
        let (Binding::FxSelectors(deck, slot), true) = self.binding(message)? else {
            return None;
        };
        buttons.fx_selectors()?;
        buttons[deck].fx?;
        Some((deck, FxSelector::ALL[usize::from(slot)]))
    }

    /// Decode an optional loop bank press as a deck and zero-based pad.
    /// Consult this when [`Self::decode`] returns `None`. Register the bank
    /// for both input and feedback with [`Buttons::bind_loop_pads`].
    #[must_use]
    pub fn loop_pad_press(&self, buttons: &Buttons, message: [u8; 3]) -> Option<(Deck, u8)> {
        let (Binding::LoopPads(deck, slot), true) = self.binding(message)? else {
            return None;
        };
        buttons.loop_pads()?;
        Some((deck, slot))
    }

    /// Settings for the live BLE sender and the optional pad test.
    #[must_use]
    pub const fn pad_leds(&self) -> PadLeds {
        self.leds
    }

    /// Return a writable, unshifted pad in physical order. The last
    /// byte is the binding's lit velocity, before applying a recipe.
    #[must_use]
    pub fn pad_lamp(&self, deck: Deck, mode: PadMode, slot: u8) -> Option<[u8; 3]> {
        let binding = match mode {
            PadMode::HotCue => Binding::HotCues(deck, slot),
            PadMode::Fx => Binding::FxPads(deck, slot),
            PadMode::Other => return None,
        };
        self.lamps
            .iter()
            .find(|(key, _, _)| *key == binding)
            .map(|&(_, [status, note], on)| [status, note, on])
    }

    /// Build a BLE frame from the same layout as USB. Only real changes
    /// to known pads can start a repaint or a repeat. A refused write
    /// must not restart an entire bank on the following poll.
    #[must_use]
    pub fn ble_feedback(
        &self,
        buttons: &Buttons,
        ticks: u32,
        lights: &mut ButtonLights,
    ) -> Feedback {
        let mut frame = self.feedback(buttons, ticks);
        frame.method = self.leds.method;
        for (i, message) in frame.messages[..frame.len].iter_mut().enumerate() {
            let Some(bank) = self.lamps[i].0.pad_bank() else {
                continue;
            };
            if lights.transition(i, *message) {
                frame.changed_pads |= 1_u64 << i;
                if self.leds.writes == LedWrites::AllPads {
                    self.refresh_bank(lights, bank);
                }
            }
            *message = self.leds.method.encode(*message);
        }
        frame
    }

    /// Repaint the selected bank, including LOOP, even on reselection.
    /// A controller may ignore writes while a bank is hidden.
    pub fn refresh_pad_press(&self, lights: &mut ButtonLights, message: [u8; 3]) {
        if let Some((
            bank @ (Binding::HotCueMode(_) | Binding::FxMode(_) | Binding::LoopMode(_)),
            true,
        )) = self.binding(message)
        {
            self.refresh_bank(lights, bank);
        }
    }

    /// Repaint a hot cue or FX bank that may have ignored writes while hidden.
    pub fn refresh_pads(&self, lights: &mut ButtonLights, deck: Deck, mode: PadMode) {
        let bank = match mode {
            PadMode::HotCue => Binding::HotCueMode(deck),
            PadMode::Fx => Binding::FxMode(deck),
            PadMode::Other => return,
        };
        self.refresh_bank(lights, bank);
    }

    fn refresh_bank(&self, lights: &mut ButtonLights, bank: Binding) {
        for (index, (key, _, _)) in self.lamps.iter().enumerate() {
            if key.pad_bank() == Some(bank) {
                lights.forget(index);
            }
        }
    }

    /// Sample only this controller's writable lamps at the given 100 Hz tick.
    #[must_use]
    pub fn feedback(&self, buttons: &Buttons, ticks: u32) -> Feedback {
        let mut messages = [[0; 3]; Buttons::MAX_LAMPS];
        let mut len = self.lamps.len();
        for (i, &(key, [status, note], on)) in self.lamps.iter().enumerate() {
            let lit = match key {
                Binding::Play(d) => buttons[d].play.lit(ticks),
                Binding::Cue(d) => buttons[d].cue.lit(ticks),
                Binding::Sync(d) => buttons[d].sync.lit(ticks),
                Binding::HotCues(d, slot) | Binding::ClearCues(d, slot) => {
                    buttons[d].hot_cues[usize::from(slot)].lit(ticks)
                }
                Binding::FxPads(d, slot) => buttons[d].fx == Some(FxPad::ALL[usize::from(slot)]),
                Binding::FxSelectors(d, slot) => {
                    // Keep stable lamp indices if only loops are bound.
                    if buttons.fx_selectors().is_none() && buttons.loop_pads().is_none() {
                        len = i;
                        break;
                    }
                    buttons[d].fx.is_some()
                        && buttons.fx_selectors().is_some_and(|selected| {
                            selected[d.index()] == Some(FxSelector::ALL[usize::from(slot)])
                        })
                }
                Binding::LoopPads(d, slot) => {
                    let Some(selected) = buttons.loop_pads() else {
                        len = i;
                        break;
                    };
                    selected[d.index()] == Some(slot)
                }
                _ => unreachable!("validated lamp"),
            };
            messages[i] = [status, note, if lit { on } else { 0 }];
        }
        Feedback {
            messages,
            len,
            method: LedMethod::Mapped,
            changed_pads: 0,
        }
    }
}

/// One sample of a mapping's lamps, in stable order for this connection.
#[derive(Debug, Clone, Copy)]
pub struct Feedback {
    pub(crate) messages: [[u8; 3]; Buttons::MAX_LAMPS],
    len: usize,
    method: LedMethod,
    changed_pads: u64,
}

impl Feedback {
    /// The full repaint, including dark lamps.
    #[must_use]
    pub fn messages(&self) -> &[[u8; 3]] {
        &self.messages[..self.len]
    }

    /// Send up to `budget` changes. Cache only accepted messages.
    pub fn apply(
        &self,
        lights: &mut ButtonLights,
        budget: u32,
        send: impl FnMut([u8; 3]) -> bool,
    ) -> u32 {
        lights.apply_messages(self.messages(), budget, send)
    }

    /// Return the stable slot of a changed, previously known pad.
    #[must_use]
    pub fn changed_pad(&self, message: [u8; 3]) -> Option<usize> {
        self.messages()
            .iter()
            .position(|&m| m == message)
            .filter(|&i| self.changed_pads & (1_u64 << i) != 0)
    }

    /// Send up to `budget` writes from [`Mapping::ble_feedback`], including
    /// any repeated values needed to force explicit MIDI status bytes.
    /// Pass the last status accepted on this connection, or zero at startup.
    pub fn apply_ble(
        &self,
        lights: &mut ButtonLights,
        previous_status: u8,
        budget: u32,
        send: impl FnMut([u8; 3]) -> bool,
    ) -> u32 {
        match self.method {
            LedMethod::Alternate127 | LedMethod::OnFirst => {
                lights.apply_ordered(self.messages(), self.method, previous_status, budget, send)
            }
            _ => self.apply(lights, budget, send),
        }
    }
}
