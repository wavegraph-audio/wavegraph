//! Bind a block graph and its two output-rate loops. The FIR owns its
//! input storage, so the high-pass hands it a writer for the two phases.

extern crate alloc;

use alloc::string::String;
use wavegraph_compiler::{
    CompileError,
    build::{
        FusedSpan,
        Kernel::{self, Pure, Tick},
        compile_region,
    },
};

/// The clock that is still moving must run even when the other has settled.
fn control(
    source: &str,
    sweep: Kernel,
    velocity: Kernel,
    amp: Kernel,
) -> Result<FusedSpan, CompileError> {
    compile_region(
        source,
        "SuperSawControl",
        "controls",
        &[
            ("FilterSweep", &[], sweep),
            ("VelocitySlew", &[], velocity),
            ("Adsr", &[], amp),
            (
                "Gain",
                &["velocity", "envelope"],
                Pure("core::ops::Mul::mul"),
            ),
            (
                "ControlFrame",
                &["filter", "gain"],
                Pure("ControlFrame::new"),
            ),
        ],
    )
}

fn remainder(span: FusedSpan) -> String {
    format!(
        "{{\n{}    for frame in rest {{\n        *frame = {};\n    }}\n}}",
        span.setup,
        span.body.replace('\n', "\n        ")
    )
}

pub(super) fn compile(source: &str) -> Result<[(&'static str, String); 5], CompileError> {
    let block = compile_region(
        source,
        "SuperSawVoice",
        "audio",
        &[
            ("SevenSaws", &[], Tick("stack")),
            ("HighPass", &["in"], Tick("high_pass")),
            ("HalfBand", &["in"], Tick("decimate")),
            ("ControlBlock", &[], Tick("controls")),
            ("FilterAmp", &["audio", "controls"], Tick("filter_amp")),
        ],
    )?;
    let output = compile_region(
        source,
        "SuperSawOutput",
        "audio",
        &[
            ("Sample", &[], Tick("sample")),
            ("Frame", &[], Tick("control")),
            ("Coefficients", &["frame"], Pure("coefficients")),
            ("Level", &["frame"], Pure("level")),
            ("LowPass", &["in", "filter"], Tick("self.filter.process")),
            ("Vca", &["in", "gain"], Pure("core::ops::Mul::mul")),
        ],
    )?;
    // After the first frame the host can prove that just one branch
    // is stationary. Lift its values out of the remaining sample loop.
    let moving = control(source, Tick("sweep"), Tick("velocity"), Tick("amplitude"))?;
    let held = control(source, Pure("sweep"), Pure("velocity"), Tick("amplitude"))?;
    let sweep = control(source, Tick("sweep"), Pure("velocity"), Pure("amplitude"))?;
    Ok([
        ("voice.rs", block.body),
        ("control.rs", moving.body),
        ("held.rs", remainder(held)),
        ("sweep.rs", remainder(sweep)),
        ("output.rs", output.body),
    ])
}
