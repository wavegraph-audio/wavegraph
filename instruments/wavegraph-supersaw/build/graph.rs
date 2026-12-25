//! Bind a block graph and its two output-rate loops. The FIR owns its
//! input storage, so the high-pass hands it a writer for the two phases.

extern crate alloc;

use alloc::string::String;
use wavegraph_compiler::{
    CompileError, Module,
    build::{
        FusedSpan, FusionPlan,
        Kernel::{Pure, Tick},
    },
};

fn remainder(span: FusedSpan) -> String {
    format!(
        "{{\n{}    for frame in rest {{\n        *frame = {};\n    }}\n}}",
        span.setup,
        span.body.replace('\n', "\n        ")
    )
}

pub(super) fn plans(source: &str) -> Result<[FusionPlan<'static>; 5], CompileError> {
    let module = Module::parse(source)?;
    let block = module.plan_region(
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
    let output = module.plan_region(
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
    let moving = module.plan_region(
        "SuperSawControl",
        "controls",
        &[
            ("FilterSweep", &[], Tick("sweep")),
            ("VelocitySlew", &[], Tick("velocity")),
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
    )?;

    // After the first frame the host can prove that one branch has
    // settled. Lift its values out of the remaining sample loop and
    // keep the other clock running on the same control graph.
    let held = moving.specialize(&[
        ("FilterSweep", Pure("sweep")),
        ("VelocitySlew", Pure("velocity")),
    ])?;
    let sweep = moving.specialize(&[
        ("VelocitySlew", Pure("velocity")),
        ("Adsr", Pure("amplitude")),
    ])?;
    Ok([block, moving, held, sweep, output])
}

pub(super) fn compile(source: &str) -> Result<[(&'static str, String); 5], CompileError> {
    let [block, moving, held, sweep, output] = plans(source)?;
    Ok([
        ("voice.rs", block.emit()?.into_expression()),
        ("control.rs", moving.emit()?.into_expression()),
        ("held.rs", remainder(held.emit()?)),
        ("sweep.rs", remainder(sweep.emit()?)),
        ("output.rs", output.emit()?.into_expression()),
    ])
}
