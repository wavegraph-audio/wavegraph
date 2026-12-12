//! Sound controls for the modeled drum voices.

use crate::Voice;
use wavegraph_core::parameter::Descriptor;

pub(crate) const LINKED_DECAY_CC: u8 = 75;

pub(crate) const STOCK_KICK_HZ: f32 = 49.5;
const HZ_PER_STEP: f32 = 0.25;
const MIN_KICK_HZ: f32 = STOCK_KICK_HZ - 64.0 * HZ_PER_STEP;
const MAX_KICK_HZ: f32 = MIN_KICK_HZ + 127.0 * HZ_PER_STEP;

fn kick_at(position: f32) -> Setting {
    Setting::KickTuneHz(MIN_KICK_HZ + position * HZ_PER_STEP)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Validated dial positions and percentages fit in a byte."
)]
fn nearest_byte(value: f32) -> u8 {
    (value + 0.5) as u8
}

pub(crate) fn decay_from_midi(value: u8) -> u8 {
    u8::try_from(u16::from(value.min(127)) * 100 / 127).expect("decay is at most 100 percent")
}

fn decay_to_midi(percent: u8) -> u8 {
    // Choose the first MIDI value in this percent's bucket. Rounding down here
    // would send some settings back to the previous percent on the next read.
    u8::try_from((u16::from(percent) * 127).div_ceil(100)).expect("decay is at most 100 percent")
}

/// A sound control on the 909. Voice levels are independent of these settings.
///
/// # Controller mapping
///
/// These are WaveGraph controller assignments. A MIDI value `m` (0 to 127)
/// becomes a native [`Setting`] before it reaches the voice.
///
/// | CC | Control | What changes on a sounding strike |
/// | --- | --- | --- |
/// | 16 | Kick tune | The fundamental of the [bass drum](crate::BassDrum) becomes `33.5 + 0.25 * m` Hz. Its phase and pitch envelope carry on from the current frame. |
/// | 17 | Kick decay | The amplitude decay after the initial hold scales with the knob. The pitch sweep keeps its own time constant. |
/// | 18 | Snare decay | The [snare](crate::SnareDrum) scales its shell and wire decay times together. Their different stock times give the pitched tone and the noise different lengths. |
/// | 19 | Clap decay | The [clap](crate::HandClap) scales its final burst and darker tail, and adjusts the remaining duration of the hit. The spacing of the four bursts stays fixed. |
///
/// For each decay, `p = floor(100 * m / 127)` is a whole percent of the
/// voice's stock decay time. For example, MIDI 64 gives 50 percent. On the
/// kick this shortens the 70 ms amplitude time constant to 35 ms, while the
/// level still holds for 49 ms after a strike. Turning the knob halfway
/// through a ringing tail changes the rate at which the remaining level falls.
/// [`Tr909::control_change`](crate::Tr909::control_change) also accepts CC 75
/// to set all three decays at once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Parameter {
    /// Fundamental of the kick after its pitch sweep.
    KickTune = 16,
    /// Amplitude decay of the kick.
    KickDecay,
    /// Decay of the snare body and wires.
    SnareDecay,
    /// Decay of the clap tail.
    ClapDecay,
}

impl Parameter {
    /// Faceplate order, with the two kick controls together.
    pub const ALL: [Self; 4] = [
        Self::KickTune,
        Self::KickDecay,
        Self::SnareDecay,
        Self::ClapDecay,
    ];

    /// Seven-bit MIDI controller number.
    #[must_use]
    pub const fn cc(self) -> u8 {
        self as u8
    }

    /// Look up an independent sound control by its MIDI controller number.
    #[must_use]
    pub fn from_cc(cc: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.cc() == cc)
    }

    /// Translate a seven-bit input to the kit's native setting.
    #[must_use]
    pub fn from_midi(self, value: u8) -> Setting {
        match self {
            Self::KickTune => kick_at(f32::from(value.min(127))),
            Self::KickDecay => Setting::KickDecay(decay_from_midi(value)),
            Self::SnareDecay => Setting::SnareDecay(decay_from_midi(value)),
            Self::ClapDecay => Setting::ClapDecay(decay_from_midi(value)),
        }
    }

    #[cfg(feature = "ui")]
    pub(crate) fn dial_scale(self) -> fn(f32) -> Setting {
        fn percent(p: f32) -> u8 {
            nearest_byte(p * 100.0 / 127.0)
        }
        match self {
            Self::KickTune => kick_at,
            Self::KickDecay => |p| Setting::KickDecay(percent(p)),
            Self::SnareDecay => |p| Setting::SnareDecay(percent(p)),
            Self::ClapDecay => |p| Setting::ClapDecay(percent(p)),
        }
    }
}

/// An absolute edit in Hz or whole percent of the voice's stock decay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    /// Kick fundamental after the pitch sweep, from 33.5 to 65.25 Hz.
    KickTuneHz(f32),
    /// Kick amplitude decay, 0 through 100 percent.
    KickDecay(u8),
    /// Snare body and wire decay, 0 through 100 percent.
    SnareDecay(u8),
    /// Clap tail decay, 0 through 100 percent.
    ClapDecay(u8),
}

impl Setting {
    /// The dial addressed by this setting.
    #[must_use]
    pub const fn parameter(self) -> Parameter {
        match self {
            Self::KickTuneHz(_) => Parameter::KickTune,
            Self::KickDecay(_) => Parameter::KickDecay,
            Self::SnareDecay(_) => Parameter::SnareDecay,
            Self::ClapDecay(_) => Parameter::ClapDecay,
        }
    }

    /// Whether the voice can apply this setting.
    #[must_use]
    pub fn is_valid(self) -> bool {
        match self {
            Self::KickTuneHz(hz) => (MIN_KICK_HZ..=MAX_KICK_HZ).contains(&hz),
            Self::KickDecay(p) | Self::SnareDecay(p) | Self::ClapDecay(p) => p <= 100,
        }
    }

    /// Continuous position of a sounding setting on the dial's 127-pixel sweep.
    #[must_use]
    pub fn position(self) -> f32 {
        match self {
            Self::KickTuneHz(hz) => (hz - MIN_KICK_HZ) / HZ_PER_STEP,
            Self::KickDecay(p) | Self::SnareDecay(p) | Self::ClapDecay(p) => {
                f32::from(p) * 127.0 / 100.0
            }
        }
    }
}

/// Current kick tuning and the kick, snare, and clap decay percentages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub(crate) kick_hz: f32,
    pub(crate) decays: [u8; 3],
}

// The only writers validate the kick frequency or supply the stock frequency.
impl Eq for Controls {}

impl Controls {
    /// Start at the stock kick pitch with one decay percentage for all three voices.
    #[must_use]
    pub fn with_decay(percent: u8) -> Self {
        Self {
            kick_hz: STOCK_KICK_HZ,
            decays: [percent.min(100); 3],
        }
    }

    /// Sounding value in the parameter's native units.
    #[must_use]
    pub fn setting(self, parameter: Parameter) -> Setting {
        match parameter {
            Parameter::KickTune => Setting::KickTuneHz(self.kick_hz),
            Parameter::KickDecay => Setting::KickDecay(self.decays[0]),
            Parameter::SnareDecay => Setting::SnareDecay(self.decays[1]),
            Parameter::ClapDecay => Setting::ClapDecay(self.decays[2]),
        }
    }

    /// Seven-bit readback. Kick tuning rounds to the nearest quarter Hz.
    ///
    /// Multiple MIDI values can select the same decay. For example, both 70
    /// and 71 select 55 percent, so either edit reads back as 70. Use
    /// [`Self::setting`] to read a native setting for display or automation.
    #[must_use]
    pub fn midi_value(self, parameter: Parameter) -> u8 {
        let setting = self.setting(parameter);
        match setting {
            Setting::KickTuneHz(_) => nearest_byte(setting.position()),
            Setting::KickDecay(p) | Setting::SnareDecay(p) | Setting::ClapDecay(p) => {
                decay_to_midi(p)
            }
        }
    }

    /// Kick fundamental in Hz. MIDI 64 is the model's stock 49.5 Hz.
    #[must_use]
    pub fn kick_hz(self) -> f32 {
        self.kick_hz
    }
}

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
            Self::Ride => "RIDE",
        }
    }
}
impl Parameter {
    /// Short legends sized for a row of drum controls.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::KickTune => "BD TUNE",
            Self::KickDecay => "BD DECAY",
            Self::SnareDecay => "SD DECAY",
            Self::ClapDecay => "CLAP DECAY",
        }
    }

    /// Convert an absolute edit in native Hz or whole percent.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The value is checked for exactness and range below."
    )]
    pub fn from_native(self, value: f32) -> Option<Setting> {
        let percent = value as u8;
        if self != Self::KickTune && f32::from(percent) != value {
            return None;
        }
        let setting = match self {
            Self::KickTune => Setting::KickTuneHz(value),
            Self::KickDecay => Setting::KickDecay(percent),
            Self::SnareDecay => Setting::SnareDecay(percent),
            Self::ClapDecay => Setting::ClapDecay(percent),
        };
        setting.is_valid().then_some(setting)
    }
}

impl Setting {
    /// Native Hz or percent without rounding to a seven-bit controller.
    #[must_use]
    pub fn native_value(self) -> f32 {
        match self {
            Self::KickTuneHz(v) => v,
            Self::KickDecay(v) | Self::SnareDecay(v) | Self::ClapDecay(v) => f32::from(v),
        }
    }
}

const fn decay<const CC: u8>(key: &'static str, parameter: Parameter) -> Descriptor {
    Descriptor {
        unit: "%",
        max: 100.,
        ccs: &[CC, LINKED_DECAY_CC],
        from_midi: |value| f32::from(decay_from_midi(value)),
        ..Descriptor::controller::<CC>(key, parameter.label())
    }
}

/// Native sound controls followed by the six dry-stem levels in [Voice::ALL] order.
pub const DESCRIPTORS: &[Descriptor] = &[
    Descriptor {
        unit: "Hz",
        min: MIN_KICK_HZ,
        max: MAX_KICK_HZ,
        integer: false,
        from_midi: |v| Parameter::KickTune.from_midi(v).native_value(),
        ..Descriptor::controller::<{ Parameter::KickTune.cc() }>(
            "kick_tune",
            Parameter::KickTune.label(),
        )
    },
    decay::<{ Parameter::KickDecay.cc() }>("kick_decay", Parameter::KickDecay),
    decay::<{ Parameter::SnareDecay.cc() }>("snare_decay", Parameter::SnareDecay),
    decay::<{ Parameter::ClapDecay.cc() }>("clap_decay", Parameter::ClapDecay),
    Descriptor::controller::<{ Voice::Kick.gain_cc() }>("kick_gain", Voice::Kick.label()),
    Descriptor::controller::<{ Voice::Snare.gain_cc() }>("snare_gain", Voice::Snare.label()),
    Descriptor::controller::<{ Voice::Clap.gain_cc() }>("clap_gain", Voice::Clap.label()),
    Descriptor::controller::<{ Voice::ClosedHat.gain_cc() }>(
        "closed_hat_gain",
        Voice::ClosedHat.label(),
    ),
    Descriptor::controller::<{ Voice::OpenHat.gain_cc() }>("open_hat_gain", Voice::OpenHat.label()),
    Descriptor::controller::<{ Voice::Ride.gain_cc() }>("ride_gain", Voice::Ride.label()),
];

#[cfg(test)]
mod tests {
    #[test]
    fn every_decay_percentage_round_trips_through_midi() {
        for percent in 0..=100 {
            assert_eq!(
                super::decay_from_midi(super::decay_to_midi(percent)),
                percent
            );
        }
    }
}
