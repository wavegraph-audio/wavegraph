//! Drum kit controls in native voice and dry stem order.
use crate::{Controls, Voice};
use wavegraph_core::parameter::Descriptor;

impl Voice {
    /// Controller number assigned to this stem in the rack.
    #[must_use]
    pub const fn gain_cc(self) -> u8 {
        20u8.saturating_add(self as u8)
    }

    /// Short faceplate legend, also used for the pattern lane.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Kick => "KICK",
            Self::Snare => "SNARE",
            Self::Clap => "CLAP",
            Self::ClosedHat => "CH",
            Self::OpenHat => "OH",
            Self::Cowbell => "COWBELL",
        }
    }

    /// Factory lanes, in the same order as the kit's dry outlets.
    pub const LANES: [(u8, &'static str); Self::ALL.len()] = {
        let mut lanes = [(0, ""); Self::ALL.len()];
        let mut i = 0;
        while i < lanes.len() {
            let voice = Self::ALL[i];
            lanes[i] = (voice.midi_note(), voice.label());
            i += 1;
        }
        lanes
    };
}

impl Controls {
    /// Controllers in the same order as the four timbre knobs.
    pub const CCS: [u8; 4] = [74, 75, 71, 16];

    /// Rotary control legends in bass drum, then snare order.
    pub const LABELS: [&'static str; 4] = ["KICK TONE", "KICK DECAY", "SNARE TONE", "SNAPPY"];

    /// Current positions in the same order as the panel legends.
    #[must_use]
    pub const fn knobs(self) -> [u8; 4] {
        [
            self.kick_tone,
            self.kick_decay,
            self.snare_tone,
            self.snappy,
        ]
    }

    /// Read bass and snare settings from their four panel positions.
    #[must_use]
    pub const fn from_knobs([kick_tone, kick_decay, snare_tone, snappy]: [u8; 4]) -> Self {
        Self {
            kick_tone,
            kick_decay,
            snare_tone,
            snappy,
        }
    }
}

/// Timbre controls followed by the six dry-stem levels in [Voice::ALL] order.
pub const DESCRIPTORS: &[Descriptor] = &[
    Descriptor::controller::<{ Controls::CCS[0] }>("kick_tone", Controls::LABELS[0]),
    Descriptor::controller::<{ Controls::CCS[1] }>("kick_decay", Controls::LABELS[1]),
    Descriptor::controller::<{ Controls::CCS[2] }>("snare_tone", Controls::LABELS[2]),
    Descriptor::controller::<{ Controls::CCS[3] }>("snappy", Controls::LABELS[3]),
    Descriptor::controller::<{ Voice::Kick.gain_cc() }>("kick_gain", Voice::Kick.label()),
    Descriptor::controller::<{ Voice::Snare.gain_cc() }>("snare_gain", Voice::Snare.label()),
    Descriptor::controller::<{ Voice::ClosedHat.gain_cc() }>(
        "closed_hat_gain",
        Voice::ClosedHat.label(),
    ),
    Descriptor::controller::<{ Voice::OpenHat.gain_cc() }>("open_hat_gain", Voice::OpenHat.label()),
    Descriptor::controller::<{ Voice::Clap.gain_cc() }>("clap_gain", Voice::Clap.label()),
    Descriptor::controller::<{ Voice::Cowbell.gain_cc() }>("cowbell_gain", Voice::Cowbell.label()),
];
