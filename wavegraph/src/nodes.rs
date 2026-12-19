//! Native processes available to desktop text patches.

use crate::{InstrumentCatalog, effects};
use wavegraph_compiler::NodeSpec;
use wavegraph_core::midi::{MidiMessage, Note};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Transport {
    Stopped,
    Playing,
    Paused,
}

/// Message carried by a native node's first inlet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Message {
    Midi(MidiMessage),
    Effect(crate::rack::Edit),
    BassPreset(wavegraph_303::FactoryPreset, u8),
    Instrument(wavegraph_instrument::Message),
    /// Sequenced 303 note reached with the preceding step's gate still open.
    Slide(Note),
    /// A controller from a playing clip, retired when that clip is left.
    ClipControl(u8, u8),
    EndClip,
    Tempo(u16),
    Start,
    Pause,
    Resume,
    Stop,
}

/// Named signal ports used by the compiler. MIDI and transport share inlet zero.
pub(crate) fn spec(catalog: InstrumentCatalog, kind: &str) -> Option<NodeSpec> {
    #[cfg(feature = "media-player")]
    if kind == "media" || (cfg!(feature = "hardware") && kind == "external") {
        return Some(NodeSpec {
            inputs: &[],
            outputs: &["left", "right"],
        });
    }
    catalog
        .find(kind)
        .map(|d| NodeSpec {
            inputs: d.inputs,
            outputs: d.outputs,
        })
        .or_else(|| effects::spec(kind))
}
