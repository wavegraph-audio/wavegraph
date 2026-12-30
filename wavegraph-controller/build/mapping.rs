//! The schema is closed. Only enum variants and checked numbers become
//! Rust expressions. BLE names are emitted as escaped string literals.

extern crate alloc;

use alloc::collections::BTreeMap;
use core::fmt::Write;
use serde::Deserialize;
use std::path::Path;

// 30 original lamps, two rows of four FX selectors, and two banks of eight loops.
const MAX_LAMPS: usize = 30 + 2 * 4 + 2 * 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    ble_names: Vec<String>,
    #[serde(default)]
    ble_unit_numbers: bool,
    jog_ticks_per_turn: Option<u16>,
    #[serde(default)]
    jog_encoding: JogEncoding,
    #[serde(default)]
    reverse_tempo: bool,
    led_method: Option<String>,
    led_writes: Option<String>,
    led_gap_ms: Option<u8>,
    led_dwell_ms: Option<u16>,
    #[serde(default)]
    repair_changed_pads: bool,
    repair_interval_ms: Option<u16>,
    led_on: Option<u8>,
    #[serde(default)]
    master: BTreeMap<Master, Global>,
    #[serde(default)]
    notes: BTreeMap<Note, Button>,
    #[serde(default)]
    cc: BTreeMap<Cc, Knob>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JogEncoding {
    #[default]
    TwosComplement,
    Centered,
}

#[derive(Deserialize, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Master {
    Crossfader,
    Browse,
    Select,
    Back,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Global {
    channel: u8,
    note: Option<u8>,
    cc: Option<u8>,
}

// Preserve the public Mix Ultra lamp order within each deck.
#[derive(Deserialize, Debug, Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Note {
    Play,
    Cue,
    HotCues,
    LoopPads,
    FxPads,
    FxSelectors,
    Sync,
    Load,
    Touch,
    Stutter,
    Rewind,
    ShiftTouch,
    ClearCues,
    HotCueMode,
    LoopMode,
    FxMode,
    OtherModes,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Button {
    channels: [u8; 2],
    note: Option<u8>,
    notes: Option<Vec<u8>>,
    #[serde(default)]
    led: bool,
    led_on: Option<u8>,
}

#[derive(Deserialize, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Cc {
    Volume,
    Filter,
    Low,
    Mid,
    High,
    Tempo,
    Ring,
    Top,
    ShiftRing,
    ShiftTop,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Knob {
    channels: [u8; 2],
    cc: Number,
    #[serde(default)]
    aliases: Vec<u8>,
}

// Mixer controls on a shared channel use a distinct number per deck.
#[derive(Deserialize)]
#[serde(untagged)]
enum Number {
    Both(u8),
    Pair([u8; 2]),
}

type Address = [u8; 2];
type Bindings = BTreeMap<Address, String>;

fn bind(
    inputs: &mut Bindings,
    kind: u8,
    channel: u8,
    key: u8,
    action: String,
) -> Result<Address, String> {
    let Some(offset @ 0..=15) = channel.checked_sub(1) else {
        return Err(format!("{action}: channel {channel} outside 1..=16"));
    };
    if key > 127 {
        return Err(format!("{action}: MIDI number {key} exceeds 127"));
    }
    let address = [kind | offset, key];
    if let Some(previous) = inputs.get(&address) {
        return Err(format!("{action} and {previous} both use {address:02X?}"));
    }
    inputs.insert(address, action);
    Ok(address)
}

#[derive(Default)]
pub struct Registry {
    names: BTreeMap<String, String>,
    profiles: String,
    inputs: String,
    ultra: Option<usize>,
    ultra_leds: String,
    count: usize,
}

impl Registry {
    pub fn add(&mut self, path: &Path, source: &str) -> Result<(), String> {
        let file: File = toml::from_str(source).map_err(|e| e.to_string())?;
        let id = self.count;
        let ultra = path.ends_with("hercules/djcontrol-mix-ultra.toml");
        let ticks = file.jog_ticks_per_turn.unwrap_or(248);
        if ticks == 0 {
            return Err("jog_ticks_per_turn must be positive".into());
        }
        if file.repair_interval_ms == Some(0) {
            return Err("repair_interval_ms must be positive or omitted".into());
        }
        // Emit only known Rust variants. Keep the allowed times identical
        // to the four detents on each diagnostic encoder.
        let method = match file.led_method.as_deref().unwrap_or("mapped") {
            "mapped" => "Mapped",
            "grouped_127" => "Grouped127",
            "alternate_127" => "Alternate127",
            "note_off_0" => "NoteOff0",
            "note_off_64" => "NoteOff64",
            "on_first" => "OnFirst",
            "velocity_1" => "Velocity1",
            "velocity_126" => "Velocity126",
            _ => return Err("invalid led_method".into()),
        };
        let writes = match file.led_writes.as_deref().unwrap_or("changes") {
            "changes" => "Changes",
            "all_pads" => "AllPads",
            "repeat" => "Repeat",
            _ => return Err("invalid led_writes".into()),
        };
        let gap = file.led_gap_ms.unwrap_or(0);
        let dwell = file.led_dwell_ms.unwrap_or(500);
        if !matches!(gap, 0 | 10 | 20 | 40) {
            return Err("led_gap_ms must be 0, 10, 20, or 40".into());
        }
        if !matches!(dwell, 0 | 250 | 500 | 1000) {
            return Err("led_dwell_ms must be 0, 250, 500, or 1000".into());
        }
        let on = file.led_on.unwrap_or(127);
        if !(1..=127).contains(&on) {
            return Err("led_on must be in 1..=127".into());
        }
        if file.ble_names.is_empty() {
            return Err("expected at least one BLE name".into());
        }
        let mut names = Vec::new();
        for name in file.ble_names {
            let compact: String = name
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if compact.is_empty() || !name.is_ascii() {
                return Err(format!(
                    "expected an ASCII BLE name with letters or digits, got {name:?}"
                ));
            }
            // Reserve every accepted spelling, but keep just the base
            // name in flash. A numbered unit must include the underscore.
            let last = if file.ble_unit_numbers { 16 } else { 0 };
            for unit in 0..=last {
                let alias = if unit == 0 {
                    compact.clone()
                } else {
                    format!("{compact}{unit}")
                };
                if let Some(previous) = self.names.insert(alias, path.display().to_string()) {
                    return Err(format!("BLE name {name:?} also matches {previous}"));
                }
            }
            names.push(compact);
        }

        let mut inputs = Bindings::new();
        for (action, g) in file.master {
            let (kind, key) = match (&action, g.note, g.cc) {
                (Master::Crossfader | Master::Browse, None, Some(cc)) => (0xb0, cc),
                (Master::Select | Master::Back, Some(note), None) => (0x90, note),
                _ => return Err(format!("wrong note or cc for {action:?}")),
            };
            bind(&mut inputs, kind, g.channel, key, format!("{action:?}"))?;
        }
        for (action, knob) in file.cc {
            let numbers = match knob.cc {
                Number::Both(n) => [n, n],
                Number::Pair(pair) => pair,
            };
            for (i, deck) in ["A", "B"].into_iter().enumerate() {
                for cc in core::iter::once(numbers[i]).chain(knob.aliases.iter().copied()) {
                    bind(
                        &mut inputs,
                        0xb0,
                        knob.channels[i],
                        cc,
                        format!("{action:?}(Deck::{deck})"),
                    )?;
                }
            }
        }

        // Pad slots follow the file's physical order within each bank.
        let fx_selector = file.notes.contains_key(&Note::FxMode);
        let mut lamps = BTreeMap::new();
        for (action, button) in file.notes {
            let bank = matches!(
                action,
                Note::HotCues | Note::ClearCues | Note::LoopPads | Note::FxPads | Note::FxSelectors
            );
            let notes = match (action, button.note, button.notes) {
                (Note::HotCues | Note::ClearCues | Note::LoopPads, None, Some(v))
                    if (1..=8).contains(&v.len()) =>
                {
                    v
                }
                (Note::FxPads, None, Some(v)) if (1..=4).contains(&v.len()) => v,
                (Note::FxSelectors, None, Some(v)) if (2..=4).contains(&v.len()) => v,
                (Note::OtherModes, None, Some(v)) if !v.is_empty() => v,
                (_, Some(n), None) if !bank && action != Note::OtherModes => vec![n],
                _ => return Err(format!("invalid note or notes for {action:?}")),
            };
            if button.led
                && !matches!(
                    action,
                    Note::Play
                        | Note::Cue
                        | Note::Sync
                        | Note::HotCues
                        | Note::ClearCues
                        | Note::LoopPads
                        | Note::FxPads
                        | Note::FxSelectors
                )
            {
                return Err(format!("{action:?} has no software-controlled lamp"));
            }
            if button.led_on.is_some() && !button.led {
                return Err(format!("{action:?}: led_on requires led = true"));
            }
            let velocity = button.led_on.unwrap_or(on);
            if !(1..=127).contains(&velocity) {
                return Err(format!("{action:?}: led_on must be in 1..=127"));
            }
            for (deck, channel) in ["A", "B"].into_iter().zip(button.channels) {
                for (slot, &key) in notes.iter().enumerate() {
                    let binding = if bank {
                        format!("{action:?}(Deck::{deck}, {slot})")
                    } else {
                        format!("{action:?}(Deck::{deck})")
                    };
                    let address = bind(&mut inputs, 0x90, channel, key, binding)?;
                    if button.led {
                        // Append each optional bank after both SYNC lamps.
                        // This keeps all original lamp indexes stable.
                        let group = match action {
                            Note::LoopPads => 3,
                            Note::FxSelectors => 2,
                            Note::Sync => 1,
                            _ => 0,
                        };
                        lamps.insert((group, deck, action, slot), (address, velocity));
                    }
                    // The legacy API can encode the FX selector explicitly.
                    // It must never appear in the automatic feedback list.
                    if ultra && (button.led || action == Note::FxMode) {
                        writeln!(
                            self.ultra_leds,
                            "Binding::{} => ({address:?}, {velocity}),",
                            inputs[&address]
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
            }
        }
        if inputs.is_empty() {
            return Err("expected at least one MIDI input".into());
        }
        if lamps.len() > MAX_LAMPS {
            return Err(format!("at most {MAX_LAMPS} writable lamps per controller"));
        }
        if ultra {
            // Fixed-size callers require the original 30 lights through SYNC.
            let fixed = lamps.keys().filter(|key| key.0 <= 1).count();
            let shifted = lamps.keys().any(|key| key.2 == Note::ClearCues);
            if fixed != 30 || !fx_selector || shifted {
                return Err("Mix Ultra API needs all 30 lamps and the FX selector".into());
            }
            self.ultra = Some(id);
        }
        writeln!(
            self.profiles,
            "Mapping {{ id: {id}, names: &{names:?}, numbered: {}, ticks: {ticks},
             centered: {}, reverse_tempo: {},
             leds: PadLeds {{ method: LedMethod::{method}, writes: LedWrites::{writes},
             gap_ms: {gap}, dwell_ms: {dwell}, changed_first: {} }},
             repair_interval_ms: {}, lamps: &[",
            file.ble_unit_numbers,
            matches!(file.jog_encoding, JogEncoding::Centered),
            file.reverse_tempo,
            file.repair_changed_pads,
            file.repair_interval_ms.unwrap_or(0)
        )
        .map_err(|e| e.to_string())?;
        for (address, velocity) in lamps.values() {
            writeln!(
                self.profiles,
                "(Binding::{}, {address:?}, {velocity}),",
                inputs[address]
            )
            .map_err(|e| e.to_string())?;
        }
        self.profiles.push_str("]},\n");
        for (address, action) in inputs {
            writeln!(
                self.inputs,
                "({id}, {address:?}) => Some(Binding::{action}),"
            )
            .map_err(|e| e.to_string())?;
        }
        self.count = self.count.checked_add(1).ok_or("too many mappings")?;
        Ok(())
    }

    pub fn finish(self) -> Result<String, String> {
        let ultra = self
            .ultra
            .ok_or("missing hercules/djcontrol-mix-ultra.toml")?;
        Ok(format!(
            "pub(crate) const MAX_LAMPS: usize = {MAX_LAMPS};
             const MAPPINGS: &[Mapping] = &[{}];
             pub(crate) const ULTRA: &Mapping = &MAPPINGS[{ultra}];
             const fn lookup(id: usize, address: [u8; 2]) -> Option<Binding> {{
                 match (id, address) {{ {} _ => None }}
             }}
             pub(crate) const fn ultra_led(key: Binding, lit: bool) -> [u8; 3] {{
                 let ([status, note], velocity) = match key {{ {} _ => unreachable!() }};
                 [status, note, if lit {{ velocity }} else {{ 0 }}]
             }}",
            self.profiles, self.inputs, self.ultra_leds
        ))
    }
}
