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

/// A stationary filter and velocity can be read once. The amplitude
/// envelope may still be releasing, so its clock stays inside both loops.
fn control(source: &str, rate: fn(&'static str) -> Kernel) -> Result<FusedSpan, CompileError> {
    compile_region(
        source,
        "SuperSawControl",
        "controls",
        &[
            ("FilterSweep", &[], rate("sweep")),
            ("VelocitySlew", &[], rate("velocity")),
            ("Adsr", &[], Tick("amplitude")),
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

pub(super) fn compile(source: &str) -> Result<[(&'static str, String); 4], CompileError> {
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
    // The first frame always runs the moving graph. If that step leaves
    // both sources unchanged, specialize the remainder of this block.
    let held = control(source, Pure)?;
    let rest = format!(
        "{{\n{}    for frame in rest {{\n        *frame = {};\n    }}\n}}",
        held.setup,
        held.body.replace('\n', "\n        ")
    );
    Ok([
        ("voice.rs", block.body),
        ("control.rs", control(source, Tick)?.body),
        ("held.rs", rest),
        ("output.rs", output.body),
    ])
}
