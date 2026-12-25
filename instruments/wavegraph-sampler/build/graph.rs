//! Bind each clock to the voice that owns it. A signal can carry a pair
//! of source frames, a whole channel frame, or a scalar envelope level.

extern crate alloc;

use alloc::string::String;
use wavegraph_compiler::{
    CompileError, Module,
    build::Kernel::{Pure, Tick},
};

pub(super) fn compile(source: &str) -> Result<[(&'static str, String); 2], CompileError> {
    let module = Module::parse(source)?;
    // Put the bypass at Tone's input. The dry and shaped paths can then
    // share one copy of the decoder, interpolation, and gain operations.
    let voice = module.plan_region(
        "SamplerVoice",
        "audio",
        &[
            ("Playhead", &[], Tick("self.playhead")),
            ("Interpolate", &["window"], Pure("Window::interpolate")),
            ("Velocity", &["audio"], Tick("self.velocity")),
            ("Release", &["audio"], Tick("self.fade")),
            ("Tone", &["audio"], Tick("self.tone.process")),
        ],
    )?;
    let tone = module.plan_region(
        "SamplerTone",
        "audio",
        &[
            ("Frame", &[], Tick("frame")),
            ("Adsr.1", &[], Tick("self.amplitude")),
            ("Adsr.2", &[], Tick("self.sweep")),
            ("LowPass", &["audio", "envelope"], Tick("self.low_pass")),
            ("Vca", &["audio", "level"], Pure("amplify")),
        ],
    )?;
    Ok([
        ("voice.rs", voice.emit()?.into_expression()),
        ("tone.rs", tone.emit()?.into_expression()),
    ])
}
