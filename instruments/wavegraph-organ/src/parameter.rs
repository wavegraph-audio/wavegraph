//! Native program parameters for the organ.
use crate::{Message, Params, Voicing};
use wavegraph_core::parameter::Descriptor;

/// Tone control.
pub const TONE: u16 = DESCRIPTORS[0].id;
/// Percussion level.
pub const PERCUSSION: u16 = DESCRIPTORS[1].id;
/// Percussion decay in whole milliseconds.
pub const DECAY: u16 = DESCRIPTORS[2].id;
/// VCA release in whole milliseconds.
pub const RELEASE: u16 = DESCRIPTORS[3].id;
/// Organ sound model.
pub const VOICING: u16 = DESCRIPTORS[4].id;

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Panel positions from 0 to 127 produce at most 1000 milliseconds."
)]
fn milliseconds(value: f32) -> f32 {
    f32::from((value + 0.5) as u16)
}

pub(crate) fn decay(position: f32) -> f32 {
    milliseconds(5. + position * 495. / 127.)
}

pub(crate) fn release(position: f32) -> f32 {
    milliseconds(position * 1000. / 127.)
}

pub(crate) fn voicing(position: f32) -> f32 {
    if position < 64. { 0. } else { 1. }
}

/// Public controls in panel order, with the native millisecond scales.
pub const DESCRIPTORS: &[Descriptor] = &[
    Descriptor::controller::<74>("tone", "TONE"),
    Descriptor::controller::<16>("percussion", "PERCUSSION"),
    Descriptor {
        min: 5.,
        max: 500.,
        unit: "ms",
        from_midi: |v| decay(f32::from(v.min(127))),
        ..Descriptor::controller::<75>("decay", "DECAY")
    },
    Descriptor {
        max: 1000.,
        unit: "ms",
        from_midi: |v| release(f32::from(v.min(127))),
        ..Descriptor::controller::<72>("release", "RELEASE")
    },
    Descriptor {
        max: 1.,
        choices: &["house", "analog"],
        from_midi: |v| voicing(f32::from(v)),
        ..Descriptor::controller::<80>("voicing", "VOICING")
    },
];

impl Message {
    /// Validate a native value before turning it into a voice command.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The descriptor checks each integral range before conversion."
    )]
    pub fn from_native(id: u16, value: f32) -> Option<Self> {
        if !DESCRIPTORS.iter().find(|d| d.id == id)?.accepts(value) {
            return None;
        }
        Some(match id {
            TONE => Self::Tone(value as u8),
            PERCUSSION => Self::Percussion(value as u8),
            DECAY => Self::DecayMs(value as u16),
            RELEASE => Self::ReleaseMs(value as u16),
            VOICING => Self::Voicing(if value == 0. {
                Voicing::House
            } else {
                Voicing::Analog
            }),
            _ => return None,
        })
    }
}

impl Params {
    /// Read the selected control in native units.
    #[must_use]
    pub fn native_value(&self, id: u16) -> Option<f32> {
        Some(match id {
            TONE => f32::from(self.tone),
            PERCUSSION => f32::from(self.percussion),
            DECAY => f32::from(self.decay_ms),
            RELEASE => f32::from(self.release_ms),
            VOICING => {
                if self.voicing == Voicing::House {
                    0.
                } else {
                    1.
                }
            }
            _ => return None,
        })
    }
}
