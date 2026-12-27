//! The 303 faceplate, from a performer's hand to the voice.
//!
//! Enable the `ui` feature for the artwork, hit areas, and input scales. Each
//! presentation describes a control by its [parameter](crate::Parameter), so
//! a host can ask the selected instance's [performance](crate::Performance)
//! for its current value before painting the control or starting a gesture.
//!
//! | Presentation | Where to start |
//! | --- | --- |
//! | Desktop rack | [`rack::Layout::dial`] places the same dial for painting and hit testing. [`dial::Drag`] captures a filter control on press. |
//! | Compact encoder panel | [`encoder::cells`] lays out the eight rotary controls. [`encoder::Knob::message`] converts a physical detent into native units. |
//! | Wide touch panel | [`touch::cells`] supplies screen rectangles, switch stops, and encoder assignments. [`touch::turn`] edits the sounding setting by whole detents. |
//!
//! # Follow a cutoff edit
//!
//! A cutoff can be stored at 500 Hz even though its nearest MIDI anchors are
//! 492 and 511 Hz. A pointer press reads the exact native setting with
//! [`Performance::effective`](crate::Performance::effective). [`dial::Drag::capture`]
//! locates it between the anchors and remembers which instrument the pointer
//! pressed. Subsequent motion emits a [`Message::CutoffHz`](crate::Message::CutoffHz)
//! for that same instance. See [`cutoff`] for the interpolation.
//!
//! The host owns pointer capture, recording, undo, and the policy for a
//! manual edit during clip playback. Route a change through
//! [`Performance::edit`](crate::Performance::edit) on the captured instance
//! and send its returned message, if any, to [`Tb303::apply`]. Reading a
//! dial, beginning a gesture, and ending it each leave the setting alone.

pub mod cutoff;
pub mod dial;
pub mod encoder;
pub mod preview;
pub mod rack;
pub mod resonance;
pub mod touch;

use crate::Tb303;
use wavegraph_ui::{
    ColorPair, ColorScheme, Colorable,
    palette::{TB303, TB303_DIAL, bass, scope},
};

/// The boundaries and native changes of one pointer gesture. The original
/// cutoff API uses [`cutoff::Change`]. A shared dial emits a voice [`Message`](crate::Message).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture<V = cutoff::Change> {
    /// The pointer captured the dial. Its value has not changed.
    Begin,
    /// A live edit in the parameter's native units.
    Change(V),
    /// The pointer was released normally.
    End,
    /// The host interrupted capture, for example on focus loss.
    Cancel,
}

impl Colorable for Tb303 {
    const COLOR_SCHEME: ColorScheme = ColorScheme {
        face: TB303.body,
        surface: TB303.keys[1],
        ink: TB303.ink,
        muted: TB303_DIAL.skirt,
        accent: bass::OXIDE,
        selected: ColorPair::new(bass::LAMP_OFF, 0xFFFFFF),
        scope: scope::TB303,
        scope_center: bass::SCOPE_CENTER,
        scope_peak: bass::PEAK,
    };
}
