//! Static MIDI dispatch and feedback compiled from `mappings/<brand>/<model>.toml`.

use crate::{
    Control, Deck, EqBand, Jog,
    mix_ultra::{ButtonLights, Buttons, FxPad, Input, PadMode},
};
use wavegraph_core::midi::MidiMessage;

/// A two-deck MIDI mapping compiled into the application.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Mapping {
    id: usize,
    names: &'static [&'static str],
    repair_leds: bool,
    on: u8,
    lamps: &'static [(Binding, [u8; 2])],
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
    FxMode(Deck),
    OtherModes(Deck),
    HotCues(Deck, u8),
    ClearCues(Deck, u8),
    FxPads(Deck, u8),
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

include!(concat!(env!("OUT_DIR"), "/mappings.rs"));

impl Default for &'static Mapping {
    fn default() -> Self {
        ULTRA
    }
}

// Sign-extend a validated seven-bit relative encoder value.
const fn signed_ticks(value: u8) -> i8 {
    i8::from_ne_bytes([value << 1]) >> 1
}

impl Mapping {
    /// Match a complete advertised name, ignoring ASCII case and separators.
    #[must_use]
    pub fn from_ble_name(name: &[u8]) -> Option<&'static Self> {
        let compact = name
            .iter()
            .filter(|b| b.is_ascii_alphanumeric())
            .map(u8::to_ascii_lowercase);
        MAPPINGS.iter().find(|map| {
            map.names
                .iter()
                .any(|name| compact.clone().eq(name.bytes()))
        })
    }

    /// Whether the host should revisit unchanged lamps when the link is idle.
    #[must_use]
    pub const fn repair_leds(&self) -> bool {
        self.repair_leds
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
    #[must_use]
    pub const fn pad_mode_press(&self, message: [u8; 3]) -> Option<(Deck, PadMode)> {
        match self.binding(message) {
            Some((Binding::HotCueMode(d), true)) => Some((d, PadMode::HotCue)),
            Some((Binding::FxMode(d), true)) => Some((d, PadMode::Fx)),
            Some((Binding::OtherModes(d), true)) => Some((d, PadMode::Other)),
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
            HotCueMode(d) | OtherModes(d) if down => return Some(Gesture::LeaveFx(d)),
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
                    Ring(_) | ShiftRing(_) => Jog::Ring(signed_ticks(value)),
                    _ => Jog::Top(signed_ticks(value)),
                },
            },
            Volume(d) => Control::Volume(d, value),
            Filter(d) => Control::Filter(d, value),
            Low(d) => Control::Eq(d, EqBand::Low, value),
            Mid(d) => Control::Eq(d, EqBand::Mid, value),
            High(d) => Control::Eq(d, EqBand::High, value),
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

    /// Repaint a pad bank that may have ignored writes while hidden.
    pub fn refresh_pads(&self, lights: &mut ButtonLights, deck: Deck, mode: PadMode) {
        for (index, (key, _)) in self.lamps.iter().enumerate() {
            if matches!((key, mode),
                (Binding::HotCues(d, _), PadMode::HotCue) | (Binding::FxPads(d, _), PadMode::Fx)
                if *d == deck)
            {
                lights.forget(index);
            }
        }
    }

    /// Sample only this controller's writable lamps at the given 100 Hz tick.
    #[must_use]
    pub fn feedback(&self, buttons: &Buttons, ticks: u32) -> Feedback {
        let mut messages = [[0; 3]; Buttons::LAMPS];
        for (i, &(key, [status, note])) in self.lamps.iter().enumerate() {
            let lit = match key {
                Binding::Play(d) => buttons[d].play.lit(ticks),
                Binding::Cue(d) => buttons[d].cue.lit(ticks),
                Binding::Sync(d) => buttons[d].sync.lit(ticks),
                Binding::HotCues(d, slot) => buttons[d].hot_cues[usize::from(slot)].lit(ticks),
                Binding::FxPads(d, slot) => buttons[d].fx == Some(FxPad::ALL[usize::from(slot)]),
                _ => unreachable!("validated lamp"),
            };
            messages[i] = [status, note, if lit { self.on } else { 0 }];
        }
        Feedback {
            messages,
            len: self.lamps.len(),
        }
    }
}

/// One sample of a mapping's lamps, in stable order for this connection.
#[derive(Debug, Clone, Copy)]
pub struct Feedback {
    pub(crate) messages: [[u8; 3]; Buttons::LAMPS],
    len: usize,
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
}
