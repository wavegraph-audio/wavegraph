//! The schema is closed. Only enum variants and checked numbers become
//! Rust expressions. BLE names are emitted as escaped string literals.

extern crate alloc;

use alloc::collections::BTreeMap;
use core::fmt::Write;
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    ble_names: Vec<String>,
    #[serde(default)]
    repair_leds: bool,
    led_on: Option<u8>,
    #[serde(default)]
    master: BTreeMap<Master, Global>,
    #[serde(default)]
    notes: BTreeMap<Note, Button>,
    #[serde(default)]
    cc: BTreeMap<Cc, Knob>,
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
    FxPads,
    Sync,
    Load,
    Touch,
    Stutter,
    Rewind,
    ShiftTouch,
    ClearCues,
    HotCueMode,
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
    cc: u8,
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
            if let Some(previous) = self
                .names
                .insert(compact.clone(), path.display().to_string())
            {
                return Err(format!("BLE name {name:?} also matches {previous}"));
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
            for (deck, channel) in ["A", "B"].into_iter().zip(knob.channels) {
                bind(
                    &mut inputs,
                    0xb0,
                    channel,
                    knob.cc,
                    format!("{action:?}(Deck::{deck})"),
                )?;
            }
        }

        // Hot cue and FX slots follow the file's pad order. SYNC follows
        // both strips, even when a profile omits some of the other lamps.
        let fx_selector = file.notes.contains_key(&Note::FxMode);
        let mut lamps = BTreeMap::new();
        for (action, button) in file.notes {
            let bank = matches!(action, Note::HotCues | Note::ClearCues | Note::FxPads);
            let notes = match (action, button.note, button.notes) {
                (Note::HotCues | Note::ClearCues, None, Some(v)) if (1..=8).contains(&v.len()) => v,
                (Note::FxPads, None, Some(v)) if (1..=4).contains(&v.len()) => v,
                (Note::OtherModes, None, Some(v)) if !v.is_empty() => v,
                (_, Some(n), None) if !bank && action != Note::OtherModes => vec![n],
                _ => return Err(format!("invalid note or notes for {action:?}")),
            };
            if button.led
                && !matches!(
                    action,
                    Note::Play | Note::Cue | Note::Sync | Note::HotCues | Note::FxPads
                )
            {
                return Err(format!("{action:?} has no software-controlled lamp"));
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
                        lamps.insert((action == Note::Sync, deck, action, slot), address);
                    }
                    // The legacy API can encode the FX selector explicitly.
                    // It must never appear in the automatic feedback list.
                    if ultra && (button.led || action == Note::FxMode) {
                        writeln!(
                            self.ultra_leds,
                            "Binding::{} => {address:?},",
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
        if ultra {
            if lamps.len() != 30 || !fx_selector {
                return Err("Mix Ultra API needs all 30 lamps and the FX selector".into());
            }
            self.ultra = Some(id);
        }
        writeln!(
            self.profiles,
            "Mapping {{ id: {id}, names: &{names:?}, repair_leds: {}, on: {on}, lamps: &[",
            file.repair_leds
        )
        .map_err(|e| e.to_string())?;
        for address in lamps.values() {
            writeln!(
                self.profiles,
                "(Binding::{}, {address:?}),",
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
            "const MAPPINGS: &[Mapping] = &[{}];
             pub(crate) const ULTRA: &Mapping = &MAPPINGS[{ultra}];
             const fn lookup(id: usize, address: [u8; 2]) -> Option<Binding> {{
                 match (id, address) {{ {} _ => None }}
             }}
             pub(crate) const fn ultra_led(key: Binding, lit: bool) -> [u8; 3] {{
                 let [status, note] = match key {{ {} _ => unreachable!() }};
                 [status, note, if lit {{ ULTRA.on }} else {{ 0 }}]
             }}",
            self.profiles, self.inputs, self.ultra_leds
        ))
    }
}
