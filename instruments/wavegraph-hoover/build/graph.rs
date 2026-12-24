//! The bank is the rate boundary. One call consumes a span of shared
//! modulation and produces a span of dry audio. The per-key graph
//! supplies the sample loop inside that call.

extern crate alloc;

use alloc::string::String;
use wavegraph_compiler::{
    CompileError,
    build::{
        Kernel::{self, Pure, Tick},
        compile_region,
    },
};

fn voice(source: &str, contour: Kernel) -> Result<String, CompileError> {
    let span = compile_region(
        source,
        "HooverVoice",
        "audio",
        &[
            ("Contour", &[], contour),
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
    // Each key reads the recorded modulation at the same frame index
    // and adds directly to the dry sum. No private sample buffer is needed.
    Ok(format!(
        "{{
{}    for (frame, out) in frames.iter().zip(dry) {{
        let modulation = || frame;
        *out += {};
    }}
}}",
        span.setup,
        span.body.replace('\n', "\n        ")
    ))
}

pub(super) fn compile(source: &str) -> Result<[(&'static str, String); 3], CompileError> {
    let block = compile_region(
        source,
        "Hoover",
        "audio",
        &[
            ("Modulation", &[], Tick("modulation")),
            ("VoiceBank", &["modulation"], Tick("bank")),
            ("Chorus", &["dry"], Tick("ensemble")),
        ],
    )?;
    Ok([
        ("block.rs", block.into_expression()),
        ("ramp.rs", voice(source, Tick("envelope"))?),
        ("held.rs", voice(source, Pure("envelope"))?),
    ])
}
