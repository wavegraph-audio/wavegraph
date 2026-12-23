//! Each instance borrows one part of the current voice for one sample.

extern crate alloc;

use alloc::string::String;
use wavegraph_compiler::{
    CompileError,
    build::{
        Kernel::{Pure, Tick},
        compile_region,
    },
};

pub(super) fn compile(source: &str) -> Result<String, CompileError> {
    let span = compile_region(
        source,
        "FmVoice",
        "audio",
        &[
            ("Adsr.1", &[], Tick("volume")),
            ("Adsr.2", &[], Tick("brightness")),
            ("Adsr.3", &[], Tick("pitch")),
            ("Bend", &["level"], Pure("bend")),
            ("Step.1", &["bend"], Pure("carrier_step")),
            ("Step.2", &["bend"], Pure("mod_step")),
            ("Zero", &[], Pure("i32::default")),
            ("Sine.1", &["step", "offset"], Tick("self.carrier.tick")),
            ("Sine.2", &["step", "offset"], Tick("modulate")),
            ("PhaseOffset", &["sample", "level"], Pure("offset")),
            ("Vca", &["sample", "level", "step"], Pure("amplify")),
        ],
    )?;
    // The bank visits one voice at a time. Its only invariant is the
    // zero phase input, which folds to a literal at compile time.
    Ok(format!("{{\n{}{}\n}}", span.setup, span.body))
}
