//! The bank is the rate boundary. One call consumes a span of shared
//! modulation and produces a span of dry audio. The per-key graph
//! supplies the sample loop inside that call.

extern crate alloc;

use alloc::string::String;
use wavegraph_compiler::{
    CompileError, Module,
    build::{
        FusedSpan,
        Kernel::{Pure, Tick},
    },
};

fn voice(span: FusedSpan) -> String {
    // Each key reads the recorded modulation at the same frame index
    // and adds directly to the dry sum. No private sample buffer is needed.
    format!(
        "{{
{}    for (frame, out) in frames.iter().zip(dry) {{
        let modulation = || frame;
        *out += {};
    }}
}}",
        span.setup,
        span.body.replace('\n', "\n        ")
    )
}

pub(super) fn compile(source: &str) -> Result<[(&'static str, String); 3], CompileError> {
    let module = Module::parse(source)?;
    let block = module.plan_region(
        "Hoover",
        "audio",
        &[
            ("Modulation", &[], Tick("modulation")),
            ("VoiceBank", &["modulation"], Tick("bank")),
            ("Chorus", &["dry"], Tick("ensemble")),
        ],
    )?;
    let ramp = module.plan_region(
        "HooverVoice",
        "audio",
        &[
            ("Contour", &[], Tick("envelope")),
            ("Pitch", &["level"], Pure("pitch")),
            ("Cutoff", &["level"], Pure("tone.filter_coefficient")),
            ("Phase", &["step"], Tick("phase")),
            ("ModulationFrame", &[], Tick("modulation")),
            ("Pulse", &["phase", "width"], Pure("Phase::pulse")),
            ("Saw", &["phase", "width"], Pure("tone.saw")),
            ("Sub", &["phase"], Pure("tone.sub")),
            (
                "OscillatorMix",
                &["bias", "pulse", "saw", "sub"],
                Pure("Frame::mix"),
            ),
            ("HighPass", &["in"], Tick("high_pass")),
            ("ResonantLowPass", &["in", "coefficient"], Tick("low_pass")),
            ("Vca", &["in", "level"], Pure("amplify")),
        ],
    )?;

    // During sustain the contour is constant. Its pitch and cutoff can
    // move to setup while the phase and filter memory keep advancing.
    let held = ramp.specialize(&[("Contour", Pure("envelope"))])?;
    Ok([
        ("block.rs", block.emit()?.into_expression()),
        ("ramp.rs", voice(ramp.emit()?)),
        ("held.rs", voice(held.emit()?)),
    ])
}
