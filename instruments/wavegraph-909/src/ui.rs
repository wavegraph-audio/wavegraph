//! Faceplate legends, colors, and native dial gestures for the 909.

use crate::{Controls, Parameter, Setting, Tr909};
use wavegraph_core::parameter::ParameterRef;
use wavegraph_ui::gesture;
pub use wavegraph_ui::gesture::Gesture;
use wavegraph_ui::{
    ColorPair, ColorScheme, Colorable,
    palette::{TR909, drums, scope},
};

/// A gesture addressed to the 909 instance and dial captured on press.
pub type Edit<E> = gesture::Edit<ParameterRef<E, Parameter>, Setting>;

/// A pointer captured on a native 909 dial.
pub type Drag<E> = gesture::DialDrag<ParameterRef<E, Parameter>, Setting>;

/// Capture a dial at its sounding value. Hosts retain the capture until release or cancel.
///
/// Upward travel of one logical pixel moves Kick Tune by 0.25 Hz. Fine motion
/// uses 0.12 of that distance, or 0.03 Hz per pixel. The capture starts from
/// the native frequency, so grabbing the dial again preserves a fine edit
/// between MIDI values. Decay dials accumulate fractional motion and emit a
/// change when the nearest whole percent changes.
///
/// ```
/// use wavegraph_909::{Controls, Parameter, Setting, ui::{Gesture, capture}};
///
/// let controls = Controls::with_decay(55);
/// let (mut drag, begin) = capture("tr909.2", Parameter::KickTune, controls, 40.0).unwrap();
/// let edit = drag.move_to(39.0, false).unwrap();
/// assert_eq!(edit.gesture, Gesture::Change(Setting::KickTuneHz(49.75)));
/// assert_eq!(edit.target, begin.target);
/// assert_eq!(drag.end().target.entity, "tr909.2");
/// ```
#[must_use]
pub fn capture<E: Copy>(
    entity: E,
    parameter: Parameter,
    controls: Controls,
    y: f32,
) -> Option<(Drag<E>, Edit<E>)> {
    Drag::begin(
        ParameterRef { entity, parameter },
        controls.setting(parameter).position(),
        y,
        parameter.dial_scale(),
    )
}

impl Colorable for Tr909<'_> {
    const COLOR_SCHEME: ColorScheme = ColorScheme {
        face: TR909.body,
        surface: TR909.keys[0],
        ink: TR909.ink,
        muted: TR909.legend,
        // Small printed legends on the ivory face need a darker orange than the lamps.
        accent: 0x943408,
        selected: ColorPair::new(0x842808, 0xFFFFFF),
        scope: scope::TR909,
        scope_center: drums::OFF_909.1,
        scope_peak: drums::STRIKE_909.1,
    };
}

impl crate::Voice {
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

impl Tr909<'_> {
    /// Legends for the independent modeled voice decays in `set_decay` order.
    pub const DECAY_LABELS: [&'static str; 3] = ["KICK DECAY", "SNARE DECAY", "CLAP DECAY"];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fine_decay_motion_accumulates_between_whole_percent_steps() {
        let controls = Controls::with_decay(55);
        let (mut drag, begin) =
            capture("tr909.2", Parameter::SnareDecay, controls, 10.0).expect("valid capture");
        assert_eq!(begin.gesture, Gesture::Begin);
        assert!(drag.move_to(9.0, true).is_none());
        assert!(drag.move_to(6.0, true).is_none());
        let change = drag.move_to(4.0, true).expect("one percent");
        assert_eq!(change.target, begin.target);
        assert_eq!(change.gesture, Gesture::Change(Setting::SnareDecay(56)));
        let end = drag.end();
        assert_eq!(end.target, begin.target);
        assert_eq!(end.gesture, Gesture::End);
    }
}
