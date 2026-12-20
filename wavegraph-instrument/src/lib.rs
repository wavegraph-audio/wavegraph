//! Instruments that a host can register by adding one static definition to its catalog.
//!
//! Build a voice once, on the setup thread. The audio graph delivers frame-stamped
//! events through `Process`. A faceplate reads a submitted snapshot and addresses
//! edits to the instance captured on press. Each instrument versions its saved sound.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod panel;
mod snapshot;

use alloc::{boxed::Box, string::String, vec::Vec};
use core::{fmt, ops::Range};
pub use panel::{Canvas, Capture, Control, DialPanel, Faceplate, Layout, label, paint};
pub use snapshot::{Snapshot, Sound};
use wavegraph_core::sample::I24;
use wavegraph_core::{
    InstrumentId, Process, ProcessContext,
    midi::{MidiMessage, Note},
    parameter::Descriptor,
};
pub use wavegraph_ui as ui;

/// One native-unit edit. The stable key is scoped to its instrument kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    /// Stable parameter key.
    pub id: u16,
    /// Value in the units understood by the instrument.
    pub value: f32,
}

/// Timed input to a catalog instrument. A host selects the instance before delivery.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Message {
    /// Note, controller, or all-notes-off input.
    Midi(MidiMessage),
    /// Note connected to the previous one by a sequenced slide.
    Slide(Note),
    /// A clip takes over a MIDI controller.
    ClipControl(u8, u8),
    /// Release ownership when leaving the clip.
    EndClip,
    /// Start or stop the transport and release sounding notes.
    Reset,
    /// Apply a validated native-unit edit.
    Set(Setting),
    /// Recall an instrument preset by its index in this definition.
    Preset(usize),
}

/// One playable instance. Capture a fixed concrete sound type for its lifetime.
/// Both methods on the render path must be bounded and allocation-free after setup.
pub trait Instrument: Process<Message, I24> + Send {
    /// Copy editable and sounding controls into a reusable snapshot.
    fn capture(&self, target: &mut Snapshot);
    /// Restore versioned instrument data during setup.
    ///
    /// # Errors
    /// Reject malformed data or settings the instrument cannot represent.
    fn restore(&mut self, sound: &[u8]) -> Result<(), String>;
}

/// Run a voice between frame-stamped events. Simultaneous edits preserve input order.
pub fn render_events<I>(
    instrument: &mut I,
    cx: &mut ProcessContext<'_, '_, Message, I24>,
    apply: fn(&mut I, Message),
    render: fn(&mut I, &mut [&mut [I24]], Range<usize>),
) {
    let mut start = 0;
    for event in cx.events {
        if start < event.frame {
            render(instrument, cx.outputs, start..event.frame);
        }
        apply(instrument, event.message);
        start = event.frame;
    }
    if start < cx.frames {
        render(instrument, cx.outputs, start..cx.frames);
    }
}

/// Resolve a MIDI receive key (including aliases) to its native drum lane.
pub type DrumMap = fn(u8) -> Option<usize>;

/// Note articulation and the names used by a folded drum editor.
#[derive(Clone, Copy, Debug)]
pub enum Notes {
    /// One note with optional legato slides.
    Bass,
    /// Pitched note-ons with matching releases.
    Pitched,
    /// Independently struck voices. Receive keys can include aliases.
    Drums {
        /// Preferred keys and labels in display order.
        lanes: &'static [(u8, &'static str)],
        /// Map receive keys and their aliases to the index in `lanes`.
        lane: DrumMap,
    },
}

impl Notes {
    /// Map drum pitches to lane indices, including alternate receive keys.
    #[must_use]
    pub const fn drum_map(self) -> Option<DrumMap> {
        match self {
            Self::Drums { lane, .. } => Some(lane),
            Self::Bass | Self::Pitched => None,
        }
    }
}

/// Everything a host needs to offer one statically linked instrument kind.
#[derive(Clone, Copy)]
pub struct InstrumentDefinition {
    /// Stable WGL and saved-project identity, independent of catalog order.
    pub kind: &'static str,
    /// Name displayed in the instrument picker.
    pub name: &'static str,
    /// Named signal inputs, in processor order. MIDI is separate.
    pub inputs: &'static [&'static str],
    /// Named signal outputs, in processor order.
    pub outputs: &'static [&'static str],
    /// Rules for notes and drum lanes.
    pub notes: Notes,
    /// Native controls in display order, including ones omitted on a folded panel.
    pub parameters: &'static [Control],
    /// Native parameter definitions shared with controller and remote clients.
    /// These remain valid across display layouts and reordered panels.
    pub descriptors: &'static [Descriptor],
    /// Authored presentations and their hit targets.
    pub faceplate: &'static dyn Faceplate,
    /// Browse the instrument's own factory bank. Return None past the last entry.
    pub preset: fn(usize) -> Option<&'static str>,
    /// Validate a control edit before it enters the audio queue.
    pub accepts: fn(Setting) -> bool,
    /// Create an independent instance at the graph sample rate with saved or patch options.
    pub create: Constructor,
}

/// Construct a voice on the setup thread.
pub type Constructor = fn(u32, &[(String, String)]) -> Result<Box<dyn Instrument>, String>;

impl InstrumentDefinition {
    /// Check a linked instrument's public parameter contract during registration.
    /// A linked controller can appear on several parameters. Each ID and key
    /// must still select exactly one parameter within the instrument.
    ///
    /// # Errors
    /// Reports ambiguous names, malformed domains or mappings, and panel
    /// controls without a corresponding definition.
    pub fn validate_descriptors(&self) -> Result<(), String> {
        for (i, d) in self.descriptors.iter().enumerate() {
            let unique = !self.descriptors[..i]
                .iter()
                .any(|other| d.id == other.id || d.key == other.key);
            let choices = d.choices.is_empty()
                || (d.integer
                    && d.min == 0.
                    && u16::try_from(d.choices.len().saturating_sub(1))
                        .is_ok_and(|last| f32::from(last) == d.max)
                    && d.choices
                        .iter()
                        .enumerate()
                        .all(|(n, label)| !label.is_empty() && !d.choices[..n].contains(label)));
            if !unique
                || !d.key.split('.').all(InstrumentId::valid_kind)
                || d.label.is_empty()
                || !d.accepts(d.min)
                || !d.accepts(d.max)
                || !choices
                || d.ccs
                    .iter()
                    .enumerate()
                    .any(|(n, cc)| *cc > 127 || d.ccs[..n].contains(cc))
            {
                return Err(alloc::format!(
                    "invalid or duplicate parameter '{}' on '{}'",
                    d.key,
                    self.kind
                ));
            }
        }
        for control in self.parameters {
            if !self.descriptors.iter().any(|d| d.id == control.id) {
                return Err(alloc::format!(
                    "missing descriptor for '{}' on '{}'",
                    control.label,
                    self.kind
                ));
            }
        }
        Ok(())
    }

    /// Create an independent voice and apply its WGL options.
    ///
    /// # Errors
    /// Reports invalid sample rates and options supplied to the instrument.
    pub fn instantiate(
        &self,
        rate: u32,
        options: &[(String, String)],
    ) -> Result<Box<dyn Instrument>, String> {
        if rate == 0 {
            return Err("sample rate must be nonzero".into());
        }
        (self.create)(rate, options)
    }
}

impl fmt::Debug for InstrumentDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstrumentDefinition")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Encode a sound made entirely of native numeric settings. The version and
/// stable parameter IDs let a device add controls without relying on field order.
#[must_use]
pub fn save_settings(settings: impl IntoIterator<Item = Setting>) -> Vec<u8> {
    let mut bytes = Vec::from([1]);
    for setting in settings {
        bytes.extend(setting.id.to_le_bytes());
        bytes.extend(setting.value.to_le_bytes());
    }
    bytes
}

/// Decode a numeric sound completely before applying its edits during setup.
///
/// # Errors
/// Rejects unknown versions, truncated records, repeated IDs, or invalid values.
pub fn load_settings(bytes: &[u8], accepts: fn(Setting) -> bool) -> Result<Vec<Setting>, String> {
    let Some((&1, records)) = bytes.split_first() else {
        return Err("unsupported sound version".into());
    };
    let (words, remainder) = records.as_chunks::<6>();
    if !remainder.is_empty() {
        return Err("incomplete instrument setting".into());
    }
    let mut settings = Vec::with_capacity(words.len());
    for word in words {
        let id = u16::from_le_bytes([word[0], word[1]]);
        let value = f32::from_le_bytes([word[2], word[3], word[4], word[5]]);
        let setting = Setting { id, value };
        if !value.is_finite() || !accepts(setting) || settings.iter().any(|s: &Setting| s.id == id)
        {
            return Err("invalid or repeated instrument setting".into());
        }
        settings.push(setting);
    }
    Ok(settings)
}

/// Combine four timbre dials with the rack's six voice gains, in kit lane order.
#[must_use]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The four timbre controls and six MIDI gain lanes fit the fixed arrays."
)]
pub const fn drum_controls(timbre: [Control; 4], lanes: &[(u8, &'static str); 6]) -> [Control; 10] {
    let mut controls = [timbre[0]; 10];
    let mut i = 0;
    while i < 4 {
        controls[i] = timbre[i];
        i += 1;
    }
    let mut lane = 0u8;
    while lane < 6 {
        controls[i] = Control {
            id: DRUM_GAIN_CCS.start as u16 + lane as u16,
            label: lanes[lane as usize].1,
            position: |v| v,
            value: nearest_integer,
        };
        lane += 1;
        i += 1;
    }
    controls
}

/// MIDI CCs for per-voice rack levels in drum lane order.
pub const DRUM_GAIN_CCS: Range<u8> = 20..26;

/// Parse a numeric WGL option without silently changing an out-of-range value.
///
/// # Errors
/// Reports the option name and expected range on invalid input.
pub fn option<T: core::str::FromStr + PartialOrd + fmt::Display>(
    key: &str,
    text: &str,
    range: core::ops::RangeInclusive<T>,
) -> Result<T, String> {
    text.parse()
        .ok()
        .filter(|v| range.contains(v))
        .ok_or_else(|| {
            alloc::format!(
                "{key} must be between {} and {}",
                range.start(),
                range.end()
            )
        })
}

/// Round a nonnegative native dial value to a whole unit up to 65535.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::arithmetic_side_effects,
    reason = "The unsigned conversion saturates outside the dial range."
)]
pub fn nearest_integer(value: f32) -> f32 {
    f32::from((value + 0.5) as u16)
}

/// Parse an exact integral control value.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "The conversion is checked for range and exactness."
)]
pub fn byte(value: f32, max: u8) -> Option<u8> {
    let n = value as u8;
    (n <= max && f32::from(n) == value).then_some(n)
}

/// Resolve a drum gain edit to its lane and seven-bit native gain.
#[must_use]
pub fn drum_gain(setting: Setting) -> Option<(usize, u8)> {
    let cc = u8::try_from(setting.id).ok()?;
    DRUM_GAIN_CCS.contains(&cc).then_some(())?;
    Some((
        usize::from(cc.saturating_sub(DRUM_GAIN_CCS.start)),
        byte(setting.value, 127)?,
    ))
}

/// Write the six rack voice gains into a saved drum sound.
pub fn gain_settings(levels: [u8; 6]) -> impl Iterator<Item = Setting> {
    DRUM_GAIN_CCS.zip(levels).map(|(cc, v)| Setting {
        id: u16::from(cc),
        value: f32::from(v),
    })
}
